//! Small helpers over quick-xml.

use std::borrow::Cow;

use anyhow::{Context, Result};
use quick_xml::events::BytesStart;

/// The value of the attribute whose local name is `name`, unescaped.
pub fn attr<'a>(e: &'a BytesStart<'a>, name: &[u8]) -> Result<Option<Cow<'a, str>>> {
    for a in e.attributes().with_checks(false) {
        let a = a?;
        if a.key.local_name().as_ref() == name {
            return Ok(Some(match a.value {
                Cow::Borrowed(b) => {
                    let s = std::str::from_utf8(b).context("attribute is not UTF-8")?;
                    if s.contains('&') {
                        Cow::Owned(quick_xml::escape::unescape(s)?.into_owned())
                    } else {
                        Cow::Borrowed(s)
                    }
                }
                Cow::Owned(v) => {
                    let s = String::from_utf8(v).context("attribute is not UTF-8")?;
                    Cow::Owned(quick_xml::escape::unescape(&s)?.into_owned())
                }
            }));
        }
    }
    Ok(None)
}

pub fn number<T: std::str::FromStr>(e: &BytesStart<'_>, name: &[u8]) -> Result<Option<T>> {
    match attr(e, name)? {
        None => Ok(None),
        Some(v) => v.trim().parse().map(Some).map_err(|_| {
            anyhow::anyhow!(
                "attribute {} = '{v}' is not a number",
                String::from_utf8_lossy(name)
            )
        }),
    }
}

/// Text escaped for an XML attribute.
pub fn escape(text: &str) -> Cow<'_, str> {
    quick_xml::escape::escape(text)
}
