use super::{Node, attr, child, number};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Theme {
    colors: HashMap<String, u32>,
    mapping: HashMap<String, String>,
}

fn hex(v: &str) -> Option<u32> {
    (v.len() == 6)
        .then(|| u32::from_str_radix(v, 16).ok())
        .flatten()
}

fn adjusted(color: u32, transform: Node<'_, '_>) -> u32 {
    let mut rgb = [color >> 16, (color >> 8) & 255, color & 255].map(|v| v as f32);
    for op in transform.children().filter(Node::is_element).take(12) {
        let Some(v) = number(op, "val").map(|n| (n / 100000.).clamp(0., 1.)) else {
            continue;
        };
        for channel in &mut rgb {
            *channel = match op.tag_name().name() {
                "lumMod" | "shade" => *channel * v,
                "lumOff" => *channel + v * 255.,
                "tint" => 255. - (255. - *channel) * v,
                _ => *channel,
            }
            .clamp(0., 255.);
        }
    }
    rgb.into_iter().fold(0, |n, c| (n << 8) | c.round() as u32)
}

impl Theme {
    pub(super) fn accent(&self) -> u32 {
        self.colors.get("accent1").copied().unwrap_or(0x4472c4)
    }
    pub(super) fn load(&mut self, theme: &str) {
        let Some(doc) = super::super::xml(theme) else {
            return;
        };
        let Some(scheme) =
            child(doc.root_element(), "themeElements").and_then(|n| child(n, "clrScheme"))
        else {
            return;
        };
        for entry in scheme.children().filter(Node::is_element).take(16) {
            let name = entry.tag_name().name();
            if name.len() <= 16
                && let Some(value) = self.color(entry)
            {
                self.colors.insert(name.into(), value);
            }
        }
    }
    pub(super) fn map(&mut self, root: Node<'_, '_>) {
        if let Some(map) = child(root, "clrMap")
            .or_else(|| child(root, "clrMapOvr").and_then(|m| child(m, "overrideClrMapping")))
        {
            for a in map.attributes().take(16) {
                if a.name().len() <= 16 && a.value().len() <= 16 {
                    self.mapping.insert(a.name().into(), a.value().into());
                }
            }
        }
    }
    pub(super) fn color(&self, node: Node<'_, '_>) -> Option<u32> {
        let s = node
            .children()
            .find(|n| matches!(n.tag_name().name(), "srgbClr" | "sysClr" | "schemeClr"))?;
        let value = match s.tag_name().name() {
            "srgbClr" => hex(attr(s, "val")?)?,
            "sysClr" => hex(attr(s, "lastClr")?)?,
            _ => {
                let key = attr(s, "val")?;
                let key = self.mapping.get(key).map_or(
                    match key {
                        "bg1" => "lt1",
                        "bg2" => "lt2",
                        "tx1" => "dk1",
                        "tx2" => "dk2",
                        v => v,
                    },
                    String::as_str,
                );
                *self.colors.get(key).unwrap_or(&match key {
                    "dk1" => 0x000000,
                    "lt1" => 0xffffff,
                    "dk2" => 0x203864,
                    "lt2" => 0xe7e6e6,
                    "accent1" => 0x4472c4,
                    "accent2" => 0xed7d31,
                    "accent3" => 0xa5a5a5,
                    "accent4" => 0xffc000,
                    "accent5" => 0x5b9bd5,
                    "accent6" => 0x70ad47,
                    _ => return None,
                })
            }
        };
        Some(adjusted(value, s))
    }
    pub(super) fn fill(&self, n: Node<'_, '_>) -> Option<u32> {
        self.color(
            child(n, "solidFill")
                .or_else(|| child(child(child(n, "gradFill")?, "gsLst")?, "gs"))?,
        )
    }
}
