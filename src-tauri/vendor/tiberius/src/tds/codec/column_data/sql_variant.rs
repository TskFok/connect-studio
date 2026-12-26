use std::convert::TryFrom;

#[cfg(feature = "tds73")]
use crate::time::{Date, DateTime2, DateTimeOffset, Time};
use crate::{
    error::Error,
    sql_read_bytes::SqlReadBytes,
    tds::{Collation, Numeric},
    ColumnData, FixedLenType, VarLenType,
};

/// Decode a `sql_variant` into the data of its base type. Every value carries its own
/// type: the total length, the base type, the length of the type properties, the
/// properties and the data. A length of zero is a NULL.
pub(crate) async fn decode<R>(src: &mut R) -> crate::Result<ColumnData<'static>>
where
    R: SqlReadBytes + Unpin,
{
    let len = src.read_u32_le().await? as usize;

    if len == 0 {
        return Ok(ColumnData::String(None));
    }

    let ty = src.read_u8().await?;
    let props_len = src.read_u8().await? as usize;

    let invalid =
        || Error::Protocol(format!("sql_variant: invalid value of type {:#x}", ty).into());
    let len = len.checked_sub(2 + props_len).ok_or_else(invalid)?;

    if let Ok(ty) = FixedLenType::try_from(ty) {
        return super::fixed_len::decode(src, &ty).await;
    }

    let res = match VarLenType::try_from(ty).map_err(|_| invalid())? {
        VarLenType::Guid => super::guid::decode_value(src).await?,
        VarLenType::Decimaln | VarLenType::Numericn => {
            src.read_u8().await?; // precision
            let scale = src.read_u8().await?;
            let len = u8::try_from(len).map_err(|_| invalid())?;

            ColumnData::Numeric(Some(Numeric::decode_value(src, len, scale).await?))
        }
        VarLenType::BigBinary | VarLenType::BigVarBin => {
            src.read_u16_le().await?; // maximum length

            ColumnData::Binary(Some(read_bytes(src, len).await?.into()))
        }
        ty @ (VarLenType::BigChar
        | VarLenType::BigVarChar
        | VarLenType::NChar
        | VarLenType::NVarchar) => {
            let collation = Collation::new(src.read_u32_le().await?, src.read_u8().await?);
            src.read_u16_le().await?; // maximum length
            let buf = read_bytes(src, len).await?;

            ColumnData::String(Some(super::string::from_bytes(buf, ty, Some(collation))?))
        }
        #[cfg(feature = "tds73")]
        VarLenType::Daten => ColumnData::Date(Some(Date::decode(src).await?)),
        #[cfg(feature = "tds73")]
        VarLenType::Timen => {
            let scale = src.read_u8().await? as usize;

            ColumnData::Time(Some(Time::decode(src, scale, len).await?))
        }
        #[cfg(feature = "tds73")]
        VarLenType::Datetime2 => {
            let scale = src.read_u8().await? as usize;
            let time_len = len.checked_sub(3).ok_or_else(invalid)?;

            ColumnData::DateTime2(Some(DateTime2::decode(src, scale, time_len).await?))
        }
        #[cfg(feature = "tds73")]
        VarLenType::DatetimeOffsetn => {
            let scale = src.read_u8().await? as usize;
            let time_len = len.checked_sub(5).and_then(|len| u8::try_from(len).ok());
            let time_len = time_len.ok_or_else(invalid)?;

            ColumnData::DateTimeOffset(Some(DateTimeOffset::decode(src, scale, time_len).await?))
        }
        _ => return Err(invalid()),
    };

    Ok(res)
}

async fn read_bytes<R>(src: &mut R, len: usize) -> crate::Result<Vec<u8>>
where
    R: SqlReadBytes + Unpin,
{
    let mut buf = Vec::new();

    for _ in 0..len {
        buf.push(src.read_u8().await?);
    }

    Ok(buf)
}
