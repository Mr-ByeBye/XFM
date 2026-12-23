//! CopyObject 的 ETag 不代表元数据和权限. 只在两侧可见属性等价时允许清理来源.
use super::*;
use crate::remote::object::listing::field as xml_field;
use roxmltree::Node;
use std::collections::{BTreeMap, BTreeSet};

#[derive(PartialEq, Default)]
pub(in crate::remote::object) struct Protection {
    properties: BTreeMap<String, Vec<u8>>,
    grants: Option<Grants>,
    tags: BTreeMap<String, String>,
}
#[derive(PartialEq)]
struct Grants {
    owner: String,
    rights: BTreeSet<(String, String, String)>,
}
impl Protection {
    pub(in crate::remote::object) fn matches(&self, other: &Self) -> io::Result<()> {
        if self != other {
            // 不把密钥标识, 用户元数据或授权主体写入诊断及清单.
            return Err(invalid());
        }
        Ok(())
    }
    fn from_headers(headers: &header::HeaderMap) -> io::Result<Self> {
        let mut out = Self::default();
        for (name, value) in headers {
            let key = name.as_str();
            if key == "x-amz-missing-meta" && value != "0" {
                return Err(invalid());
            }
            let protected = key.starts_with("x-amz-meta-")
                || key.starts_with("x-amz-server-side-encryption")
                || key.starts_with("x-amz-object-lock-")
                || matches!(
                    key,
                    "content-type"
                        | "content-encoding"
                        | "content-language"
                        | "content-disposition"
                        | "cache-control"
                        | "expires"
                        | "x-amz-website-redirect-location"
                        | "x-amz-storage-class"
                        | "x-amz-tagging-count"
                        | "x-amz-archive-status"
                );
            if protected
                && out
                    .properties
                    .insert(key.to_owned(), value.as_bytes().to_vec())
                    .is_some()
            {
                return Err(invalid());
            }
        }
        // 标准存储类允许省略响应头.
        if out
            .properties
            .get("x-amz-storage-class")
            .is_some_and(|v| v == b"STANDARD")
        {
            out.properties.remove("x-amz-storage-class");
        }
        Ok(out)
    }
    fn load_xml(&mut self, xml: &[u8], acl: bool) -> io::Result<()> {
        let doc = roxmltree::Document::parse_with_options(
            std::str::from_utf8(xml).map_err(|_| invalid())?,
            roxmltree::ParsingOptions {
                allow_dtd: false,
                nodes_limit: 4096,
            },
        )
        .map_err(|_| invalid())?;
        let root = doc.root_element();
        if root.descendants().any(|n| n.has_tag_name("Error")) {
            return Err(invalid());
        }
        if acl {
            check(root, "AccessControlPolicy", &["Owner", "AccessControlList"])?;
            let owner = child(root, "Owner")?;
            check(owner, "Owner", &["ID", "DisplayName"])?;
            let list = child(root, "AccessControlList")?;
            let mut rights = BTreeSet::new();
            for grant in list.children().filter(Node::is_element) {
                check(grant, "Grant", &["Grantee", "Permission"])?;
                let who = child(grant, "Grantee")?;
                check(
                    who,
                    "Grantee",
                    &["ID", "URI", "EmailAddress", "DisplayName"],
                )?;
                let mut principal = None;
                for (field, kind) in [
                    ("ID", "CanonicalUser"),
                    ("URI", "Group"),
                    ("EmailAddress", "AmazonCustomerByEmail"),
                ] {
                    if let Some(id) = xml_field(who, field)? {
                        if principal.is_some()
                            || id.is_empty()
                            || who
                                .attributes()
                                .any(|a| a.name() == "type" && a.value() != kind)
                        {
                            return Err(invalid());
                        }
                        principal = Some((kind.to_owned(), id.to_owned()));
                    }
                }
                let (kind, id) = principal.ok_or_else(invalid)?;
                rights.insert((kind, id, required(grant, "Permission")?));
            }
            if rights.is_empty() {
                return Err(invalid());
            }
            self.grants = Some(Grants {
                owner: required(owner, "ID")?,
                rights,
            });
        } else {
            check(root, "Tagging", &["TagSet"])?;
            let mut tags = BTreeMap::new();
            for tag in child(root, "TagSet")?.children().filter(Node::is_element) {
                check(tag, "Tag", &["Key", "Value"])?;
                let value = xml_field(tag, "Value")?.ok_or_else(invalid)?;
                if tags
                    .insert(required(tag, "Key")?, value.to_owned())
                    .is_some()
                {
                    return Err(invalid());
                }
            }
            self.tags = tags;
        }
        Ok(())
    }
}
fn required(node: Node<'_, '_>, name: &str) -> io::Result<String> {
    xml_field(node, name)?
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .ok_or_else(invalid)
}
fn child<'a, 'b>(node: Node<'a, 'b>, name: &str) -> io::Result<Node<'a, 'b>> {
    let mut children = node
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == name);
    let first = children.next().ok_or_else(invalid)?;
    if children.next().is_some() {
        return Err(invalid());
    }
    Ok(first)
}
fn check(node: Node<'_, '_>, name: &str, allowed: &[&str]) -> io::Result<()> {
    if node.tag_name().name() != name
        || node
            .children()
            .any(|n| n.is_element() && !allowed.contains(&n.tag_name().name()))
    {
        return Err(invalid());
    }
    Ok(())
}

impl Client<'_> {
    pub(in crate::remote::object) async fn protection(
        &self,
        item: &Object,
        p: &Progress,
    ) -> io::Result<Protection> {
        let head = self.object(item, true, None, p).await?;
        if length(&head)? != Some(item.size) {
            return Err(invalid());
        }
        let mut policy = Protection::from_headers(head.headers())?;
        // 仅对 AWS 原生端点额外索取对象 ACL 和标签. 无法完整读取时不允许删源.
        if self.authority.ends_with(".amazonaws.com")
            || self.authority.ends_with(".amazonaws.com.cn")
        {
            let path = format!(
                "{}/{}",
                self.bucket_path.trim_end_matches('/'),
                sign::encode(&item.key, true)
            );
            for (query, acl) in [("acl=", true), ("tagging=", false)] {
                let mut limit = 256 * 1024;
                let xml = self.xml_bytes(&path, query, &mut limit, p).await?;
                policy.load_xml(&xml, acl)?;
            }
        }
        Ok(policy)
    }
    pub(in crate::remote::object) async fn verify_copy(
        &self,
        from: &Object,
        to: &Object,
        p: &Progress,
    ) -> io::Result<()> {
        let target = self.protection(to, p).await?;
        target.matches(&self.protection(from, p).await?)
    }
    pub(in crate::remote::object) async fn cleanup_copy(
        &self,
        from: &Object,
        to: &Object,
        p: &Progress,
    ) -> io::Result<()> {
        self.verify_copy(from, to, p).await?;
        self.remove_verified(from, p).await
    }
}

#[cfg(test)]
mod tests;
