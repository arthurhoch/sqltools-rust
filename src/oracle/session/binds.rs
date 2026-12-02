use std::collections::BTreeMap;

use base64::{Engine, engine::general_purpose::STANDARD};
use bigdecimal::BigDecimal;
use chrono::{Datelike, NaiveDate, NaiveDateTime};
use oracledb::{DbType, OracleNumber, OracleTimestamp, ToDbValue};

use crate::{
    oracle::{Bind, BindType, Cell, Column, Error, Grid, Result},
    script,
};

pub(super) fn declaration(specification: &str) -> Result<Bind> {
    let (name, length) = specification
        .split_once('(')
        .map_or((specification, None), |(name, length)| {
            (name.trim_end(), Some(length))
        });
    let (kind, limits) = match name.to_ascii_uppercase().as_str() {
        "CHAR" | "NCHAR" => (BindType::Char, Some((2_000, true))),
        "VARCHAR" | "VARCHAR2" | "NVARCHAR2" => (BindType::Text, Some((4_000, true))),
        "NUMBER" | "INTEGER" => (BindType::Number, None),
        "BINARY_FLOAT" => (BindType::BinaryFloat, None),
        "BINARY_DOUBLE" => (BindType::BinaryDouble, None),
        "CLOB" => (BindType::Clob, None),
        "DATE" => (BindType::Date, None),
        "RAW" => (BindType::Binary, Some((32_767, false))),
        "REFCURSOR" => (BindType::Cursor, None),
        _ => return Err(Error::Input("Unrecognized bind variable data type.".into())),
    };
    let length = match (limits, length) {
        (Some((maximum, _)), Some(length)) => {
            let value = length
                .trim()
                .strip_suffix(')')
                .and_then(|length| length.trim().parse::<usize>().ok());
            Some(
                value
                    .filter(|length| (1..=maximum).contains(length))
                    .ok_or_else(|| {
                        Error::Input(format!(
                            "Bind variable length must be between 1 and {maximum}."
                        ))
                    })?,
            )
        }
        (Some((maximum, true)), None) => {
            return Err(Error::Input(format!(
                "Specify a bind variable length between 1 and {maximum} in parentheses."
            )));
        }
        (None, Some(_)) => {
            return Err(Error::Input(
                "This bind variable type has no length parameter.".into(),
            ));
        }
        _ => None,
    };
    Ok(Bind {
        kind,
        text: None,
        length,
    })
}

pub(super) fn bindings(
    names: &[String],
    binds: &BTreeMap<String, Bind>,
) -> Result<Vec<(String, Box<dyn ToDbValue>)>> {
    names
        .iter()
        .map(|name| {
            let bind = binds
                .get(name.as_str())
                .or_else(|| binds.get(&script::bind_name(name)))
                .ok_or_else(|| {
                    Error::Input(format!(
                        "Set :{name} in Bind Variables or declare it with VARIABLE."
                    ))
                })?;
            Ok((format!("\"{name}\""), value(name, bind)?))
        })
        .collect()
}

pub(super) fn validate_length(name: &str, bind: &Bind, text: &str) -> Result<()> {
    if let Some(limit) = bind.length {
        let bytes = if bind.kind == BindType::Binary {
            STANDARD
                .decode(text)
                .map_err(|_| Error::Input(format!("Invalid RAW value for :{name}.")))?
                .len()
        } else {
            text.len()
        };
        if bytes > limit {
            return Err(Error::Input(format!(
                "Bind :{name} exceeds its declared length of {limit} bytes."
            )));
        }
    }
    Ok(())
}

fn value(name: &str, bind: &Bind) -> Result<Box<dyn ToDbValue>> {
    let Some(text) = &bind.text else {
        return Ok(Box::new(data_type(bind.kind)));
    };
    validate_length(name, bind, text)?;
    let invalid = || Error::Input(format!("Invalid {:?} value for :{name}.", bind.kind));
    Ok(match bind.kind {
        BindType::Text | BindType::Char => Box::new(text.to_owned()),
        BindType::Clob if text.len() <= 32_767 => Box::new(text.to_owned()),
        BindType::Clob => {
            return Err(Error::Input(format!(
                "CLOB bind :{name} exceeds the thin driver's text input limit."
            )));
        }
        BindType::Number => Box::new(exact_number(text).ok_or_else(invalid)?),
        BindType::Binary => Box::new(STANDARD.decode(text).map_err(|_| invalid())?),
        BindType::BinaryFloat => Box::new(text.trim().parse::<f32>().map_err(|_| invalid())?),
        BindType::BinaryDouble => Box::new(text.trim().parse::<f64>().map_err(|_| invalid())?),
        BindType::Date => Box::new(date(text).ok_or_else(invalid)?),
        BindType::Cursor => Box::new(oracledb::DB_TYPE_CURSOR),
    })
}

fn data_type(kind: BindType) -> &'static DbType {
    match kind {
        BindType::Text => oracledb::DB_TYPE_VARCHAR,
        BindType::Char => oracledb::DB_TYPE_CHAR,
        BindType::Number => oracledb::DB_TYPE_NUMBER,
        BindType::Binary => oracledb::DB_TYPE_RAW,
        BindType::Cursor => oracledb::DB_TYPE_CURSOR,
        BindType::Date => oracledb::DB_TYPE_DATE,
        BindType::Clob => oracledb::DB_TYPE_CLOB,
        BindType::BinaryFloat => oracledb::DB_TYPE_BINARY_FLOAT,
        BindType::BinaryDouble => oracledb::DB_TYPE_BINARY_DOUBLE,
    }
}

pub(super) fn scalar_grid(name: String, bind: &Bind) -> Grid {
    let cell = match (bind.kind, &bind.text) {
        (_, None) => Cell::Null,
        (BindType::Number | BindType::BinaryFloat | BindType::BinaryDouble, Some(text)) => {
            Cell::Number(text.clone())
        }
        (BindType::Binary, Some(text)) => Cell::Binary(text.clone()),
        (_, Some(text)) => Cell::Text(text.clone()),
    };
    Grid {
        title: format!("PRINT {name}"),
        columns: vec![Column {
            name,
            data_type: data_type(bind.kind)
                .name()
                .trim_start_matches("DB_TYPE_")
                .into(),
        }],
        rows: vec![vec![cell]],
        more: None,
    }
}

fn date(text: &str) -> Option<OracleTimestamp> {
    let text = text.trim();
    let value = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S"))
        .ok()
        .or_else(|| {
            NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .ok()?
                .and_hms_opt(0, 0, 0)
        })?;
    (1..=9_999).contains(&value.year()).then(|| value.into())
}

fn exact_number(number: &str) -> Option<OracleNumber> {
    let number = number.trim();
    if number.len() > 512 {
        return None;
    }
    // Bound the exponent before normalizing or expanding decimal notation.
    if let Some((_, exponent)) = number.split_once(['e', 'E'])
        && exponent.parse::<i32>().ok()?.unsigned_abs() > 512
    {
        return None;
    }
    let decimal: BigDecimal = number.parse().ok()?;
    let decimal = decimal.normalized();
    let (coefficient, scale) = decimal.as_bigint_and_exponent();
    let digits = coefficient.to_string().trim_start_matches('-').len();
    let exponent = digits as i64 - scale - 1;
    if digits > 38 || !(-130..126).contains(&exponent) {
        return None;
    }
    decimal.to_plain_string().parse().ok()
}
