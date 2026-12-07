//! Values between Balise and each driver: a [`Stored`] becomes a parameter of the engine's
//! type, and a column comes back as a [`Stored`], which the field's type reads.

use balise_core::shape::Stored;

/// The rows a statement returned: the names of its columns, then each row's values.
#[derive(Debug, Default)]
pub struct Rows {
    pub names: Vec<String>,
    pub rows: Vec<Vec<Stored>>,
}

#[cfg(feature = "postgres")]
pub mod postgres {
    use std::error::Error;

    use balise_core::shape::Stored;
    use balise_core::time::{Date, DateTime, Time};
    use bytes::{BufMut, BytesMut};
    use tokio_postgres::types::{FromSql, IsNull, Kind, ToSql, Type, to_sql_checked};

    /// Microseconds from the Unix epoch to PostgreSQL's, 2000-01-01.
    const EPOCH_MICROS: i64 = 946_684_800_000_000;
    /// Days from the Unix epoch to PostgreSQL's.
    const EPOCH_DAYS: i32 = 10_957;

    type Failure = Box<dyn Error + Sync + Send>;

    /// A parameter, written as the type PostgreSQL expects for it.
    #[derive(Debug)]
    pub struct Param<'a>(pub &'a Stored);

    impl ToSql for Param<'_> {
        fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, Failure> {
            match self.0 {
                Stored::Null => return Ok(IsNull::Yes),
                Stored::Bool(b) => out.put_u8(u8::from(*b)),
                Stored::Integer(n) => match *ty {
                    Type::INT2 => out.put_i16(i16::try_from(*n)?),
                    Type::INT4 => out.put_i32(i32::try_from(*n)?),
                    Type::FLOAT8 => out.put_f64(*n as f64),
                    Type::FLOAT4 => out.put_f32(*n as f32),
                    Type::TEXT | Type::VARCHAR => out.put_slice(n.to_string().as_bytes()),
                    _ => out.put_i64(*n),
                },
                Stored::Float(n) => match *ty {
                    Type::FLOAT4 => out.put_f32(*n as f32),
                    _ => out.put_f64(*n),
                },
                // A JSON document: `jsonb` starts with its version.
                Stored::Text(text) if *ty == Type::JSONB => {
                    out.put_u8(1);
                    out.put_slice(text.as_bytes());
                }
                Stored::Text(text) => out.put_slice(text.as_bytes()),
                Stored::Bytes(bytes) => out.put_slice(bytes),
                Stored::Uuid(bits) => out.put_slice(&bits.to_be_bytes()),
                Stored::DateTime(at) => match *ty {
                    Type::TEXT | Type::VARCHAR => out.put_slice(at.to_string().as_bytes()),
                    _ => out.put_i64(at.as_micros() - EPOCH_MICROS),
                },
                Stored::Date(date) => match *ty {
                    Type::TEXT | Type::VARCHAR => out.put_slice(date.to_string().as_bytes()),
                    _ => out.put_i32(date.days_since_epoch() - EPOCH_DAYS),
                },
                Stored::Time(time) => match *ty {
                    Type::TEXT | Type::VARCHAR => out.put_slice(time.to_string().as_bytes()),
                    _ => out.put_i64(time.micros_since_midnight()),
                },
                Stored::List(items) => write_array(items, ty, out)?,
            }
            Ok(IsNull::No)
        }

        fn accepts(_: &Type) -> bool {
            true
        }

        to_sql_checked!();
    }

    /// An array, as PostgreSQL sends them: its dimensions, then each item with its length.
    fn write_array(items: &[Stored], ty: &Type, out: &mut BytesMut) -> Result<(), Failure> {
        let Kind::Array(member) = ty.kind() else {
            return Err(format!("a list where PostgreSQL expects `{ty}`").into());
        };
        let dimensions = i32::from(!items.is_empty());
        out.put_i32(dimensions);
        out.put_i32(i32::from(items.contains(&Stored::Null)));
        out.put_u32(member.oid());
        if !items.is_empty() {
            out.put_i32(i32::try_from(items.len())?);
            out.put_i32(1);
        }
        for item in items {
            let mut written = BytesMut::new();
            match Param(item).to_sql(member, &mut written)? {
                IsNull::Yes => out.put_i32(-1),
                IsNull::No => {
                    out.put_i32(i32::try_from(written.len())?);
                    out.put_slice(&written);
                }
            }
        }
        Ok(())
    }

    /// The items of an array of `member`, one dimension.
    fn read_array(member: &Type, raw: &[u8]) -> Result<Stored, Failure> {
        let mut at = 0;
        let mut next = |n: usize| -> Result<&[u8], Failure> {
            let part = raw
                .get(at..at + n)
                .ok_or("an array shorter than its header")?;
            at += n;
            Ok(part)
        };
        let int =
            |bytes: &[u8]| -> Result<i32, Failure> { Ok(i32::from_be_bytes(bytes.try_into()?)) };
        let dimensions = int(next(4)?)?;
        let _has_null = next(4)?;
        let _oid = next(4)?;
        if dimensions == 0 {
            return Ok(Stored::List(Vec::new()));
        }
        if dimensions != 1 {
            return Err("an array of several dimensions, which Balise does not read".into());
        }
        let count = int(next(4)?)?;
        let _lower = next(4)?;
        let mut items = Vec::with_capacity(count.max(0) as usize);
        for _ in 0..count {
            let length = int(next(4)?)?;
            match length {
                -1 => items.push(Stored::Null),
                n => {
                    let bytes = next(usize::try_from(n)?)?;
                    items.push(Column::from_sql(member, bytes)?.0);
                }
            }
        }
        Ok(Stored::List(items))
    }

    /// A column, read from the type PostgreSQL returns.
    pub struct Column(pub Stored);

    impl<'a> FromSql<'a> for Column {
        fn from_sql(ty: &Type, raw: &'a [u8]) -> Result<Column, Failure> {
            let fixed = |n: usize| -> Result<&[u8], Failure> {
                raw.get(..n)
                    .ok_or_else(|| "a value shorter than its type".into())
            };
            let value = match *ty {
                Type::BOOL => Stored::Bool(fixed(1)?[0] != 0),
                Type::INT2 => Stored::Integer(i16::from_be_bytes(fixed(2)?.try_into()?).into()),
                Type::INT4 => Stored::Integer(i32::from_be_bytes(fixed(4)?.try_into()?).into()),
                Type::INT8 => Stored::Integer(i64::from_be_bytes(fixed(8)?.try_into()?)),
                Type::FLOAT4 => Stored::Float(f32::from_be_bytes(fixed(4)?.try_into()?).into()),
                Type::FLOAT8 => Stored::Float(f64::from_be_bytes(fixed(8)?.try_into()?)),
                Type::TEXT | Type::VARCHAR | Type::BPCHAR | Type::NAME | Type::UNKNOWN => {
                    Stored::Text(std::str::from_utf8(raw)?.to_string())
                }
                Type::BYTEA => Stored::Bytes(raw.to_vec()),
                Type::UUID => Stored::Uuid(u128::from_be_bytes(fixed(16)?.try_into()?)),
                Type::TIMESTAMPTZ | Type::TIMESTAMP => {
                    let micros = i64::from_be_bytes(fixed(8)?.try_into()?);
                    DateTime::from_micros(micros + EPOCH_MICROS)
                        .map(Stored::DateTime)
                        .ok_or("a date and time out of range")?
                }
                Type::DATE => {
                    let days = i32::from_be_bytes(fixed(4)?.try_into()?);
                    Date::from_days_since_epoch(days + EPOCH_DAYS)
                        .map(Stored::Date)
                        .ok_or("a date out of range")?
                }
                Type::TIME => {
                    let micros = i64::from_be_bytes(fixed(8)?.try_into()?);
                    Time::from_micros_since_midnight(micros)
                        .map(Stored::Time)
                        .ok_or("a time out of range")?
                }
                // `jsonb` starts with its version, `1`; `json` is the text.
                Type::JSONB => {
                    Stored::Text(std::str::from_utf8(raw.get(1..).unwrap_or_default())?.to_string())
                }
                Type::JSON => Stored::Text(std::str::from_utf8(raw)?.to_string()),
                // PostGIS's types, which have no fixed number: their binary form is EWKB.
                ref spatial if matches!(spatial.name(), "geography" | "geometry") => {
                    Stored::Bytes(raw.to_vec())
                }
                ref array if matches!(array.kind(), Kind::Array(_)) => {
                    let Kind::Array(member) = array.kind() else {
                        unreachable!("matched as an array")
                    };
                    read_array(member, raw)?
                }
                ref other => {
                    return Err(format!(
                        "a column of type `{other}`, which Balise does not read: cast it in the SQL (`::bigint`, `::text`)"
                    )
                    .into());
                }
            };
            Ok(Column(value))
        }

        fn from_sql_null(_: &Type) -> Result<Column, Failure> {
            Ok(Column(Stored::Null))
        }

        fn accepts(_: &Type) -> bool {
            true
        }
    }
}

#[cfg(feature = "sqlite")]
pub mod sqlite {
    use balise_core::shape::Stored;
    use rusqlite::types::{Value, ValueRef};

    /// A parameter as SQLite stores it: booleans as integers, ids as 16 bytes, dates as text
    /// that sorts as they do.
    pub fn param(value: &Stored) -> Value {
        match value {
            Stored::Null => Value::Null,
            Stored::Bool(b) => Value::Integer(i64::from(*b)),
            Stored::Integer(n) => Value::Integer(*n),
            Stored::Float(n) => Value::Real(*n),
            Stored::Text(text) => Value::Text(text.clone()),
            Stored::Bytes(bytes) => Value::Blob(bytes.clone()),
            Stored::Uuid(bits) => Value::Blob(bits.to_be_bytes().to_vec()),
            Stored::DateTime(at) => Value::Text(at.sortable_text()),
            Stored::Date(date) => Value::Text(date.to_string()),
            Stored::Time(time) => Value::Text(time.sortable_text()),
            // SQLite has no arrays: a list of raw SQL is a JSON array, which `json_each` reads.
            Stored::List(items) => Value::Text(json_list(items)),
        }
    }

    fn json_list(items: &[Stored]) -> String {
        let items: Vec<String> = items
            .iter()
            .map(|item| match item {
                Stored::Null => "null".to_string(),
                Stored::Bool(b) => b.to_string(),
                Stored::Integer(n) => n.to_string(),
                Stored::Float(n) => format!("{n:?}"),
                Stored::List(items) => json_list(items),
                other => {
                    let mut text = String::new();
                    let value = match param(other) {
                        Value::Text(text) => text,
                        Value::Blob(bytes) => bytes.iter().map(|b| format!("{b:02x}")).collect(),
                        _ => String::new(),
                    };
                    balise_core::json::write_string(&mut text, &value);
                    text
                }
            })
            .collect();
        format!("[{}]", items.join(","))
    }

    pub fn column(value: ValueRef) -> Stored {
        match value {
            ValueRef::Null => Stored::Null,
            ValueRef::Integer(n) => Stored::Integer(n),
            ValueRef::Real(n) => Stored::Float(n),
            ValueRef::Text(text) => Stored::Text(String::from_utf8_lossy(text).into_owned()),
            ValueRef::Blob(bytes) => Stored::Bytes(bytes.to_vec()),
        }
    }
}
