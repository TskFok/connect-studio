use crate::{error::Error, sql_read_bytes::SqlReadBytes, tds::Numeric, ColumnData};

/// `money` and `smallmoney` are integers counting ten-thousandths. An `f64` cannot hold
/// all of their digits, so they are returned as a decimal with a scale of four.
pub(crate) async fn decode<R>(src: &mut R, len: u8) -> crate::Result<ColumnData<'static>>
where
    R: SqlReadBytes + Unpin,
{
    let value = match len {
        0 => return Ok(ColumnData::Numeric(None)),
        4 => i64::from(src.read_i32_le().await?),
        8 => {
            let high = i64::from(src.read_i32_le().await?);
            let low = i64::from(src.read_u32_le().await?);

            (high << 32) | low
        }
        _ => {
            return Err(Error::Protocol(
                format!("money: length of {} is invalid", len).into(),
            ))
        }
    };

    Ok(ColumnData::Numeric(Some(Numeric::new_with_scale(
        value.into(),
        4,
    ))))
}
