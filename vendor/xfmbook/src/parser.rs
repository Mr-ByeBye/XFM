// XFMBook, modified from rbook 0.7.13 by Devin Sterling (Apache-2.0).
pub(crate) mod xml;

pub(crate) type ParserResult<T> = Result<T, crate::ebook::errors::FormatError>;
