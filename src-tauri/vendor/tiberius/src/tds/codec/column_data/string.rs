use std::borrow::Cow;

use byteorder::{ByteOrder, LittleEndian};

use crate::{error::Error, sql_read_bytes::SqlReadBytes, tds::Collation, VarLenType};

pub(crate) async fn decode<R>(
    src: &mut R,
    ty: VarLenType,
    len: usize,
    collation: Option<Collation>,
) -> crate::Result<Option<Cow<'static, str>>>
where
    R: SqlReadBytes + Unpin,
{
    match super::plp::decode(src, len).await? {
        Some(buf) => from_bytes(buf, ty, collation).map(Some),
        None => Ok(None),
    }
}

/// Convert the bytes of a value of the string type `ty`.
pub(crate) fn from_bytes(
    buf: Vec<u8>,
    ty: VarLenType,
    collation: Option<Collation>,
) -> crate::Result<Cow<'static, str>> {
    use VarLenType::*;

    match ty {
        // Codepages other than UTF
        BigChar | BigVarChar => {
            let collation = collation.as_ref().unwrap();
            let encoder = collation.encoding()?;

            let s = encoder
                .decode_without_bom_handling_and_without_replacement(buf.as_ref())
                .ok_or_else(|| Error::Encoding("invalid sequence".into()))?
                .to_string();

            Ok(s.into())
        }
        // UTF-16
        _ => {
            if buf.len() % 2 != 0 {
                return Err(Error::Protocol("nvarchar: invalid plp length".into()));
            }

            let buf: Vec<_> = buf.chunks(2).map(LittleEndian::read_u16).collect();
            Ok(String::from_utf16(&buf)?.into())
        }
    }
}
