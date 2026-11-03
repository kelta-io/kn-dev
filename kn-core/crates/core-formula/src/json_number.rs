//! Lossless canonical JSON-number text, independent of source lexical spelling or f64.
use crate::context::ReadBudget;
use crate::error::Result;
use crate::limits::{Budget, exceeded};

pub(crate) fn canonical(number: &serde_json::Number, budget: &mut Budget) -> Result<String> {
    let source = number.as_str();
    // Small primitive numbers have one portable logical formatting cost. Long lexical
    // inputs additionally consume actual work before any scan or allocation.
    budget.work(source.len().saturating_sub(128))?;
    let negative = source.starts_with('-');
    let unsigned = source.strip_prefix('-').unwrap_or(source);
    let (base, exponent) = unsigned.split_once(['e', 'E']).unwrap_or((unsigned, "0"));
    let Some(first) = base.bytes().position(|byte| byte != b'0' && byte != b'.') else {
        budget.work(1)?;
        ReadBudget::new(budget).check_output(1).map_err(|_| exceeded())?;
        return Ok("0".into());
    };
    let last = base
        .bytes()
        .rposition(|byte| byte != b'0' && byte != b'.')
        .ok_or_else(exceeded)?;
    let point = base.find('.').unwrap_or(base.len());
    let leading = first - usize::from(point < first);
    let offset = point as i64 - 1 - leading as i64;
    let span = &base[first..=last];
    let count = span.len() - usize::from(span.contains('.'));
    ReadBudget::new(budget).check_output(count).map_err(|_| exceeded())?;
    let exponent = adjusted_exponent(exponent, offset, budget)?;
    let small_exponent = exponent.parse::<i64>().ok();
    let plain = small_exponent.filter(|value| (-6..=20).contains(value));
    let width = match plain {
        Some(value) if value >= 0 => {
            let integer = value as usize + 1;
            if count > integer { count + 1 } else { integer }
        }
        Some(value) => 2 + (-value - 1) as usize + count,
        None => count + usize::from(count > 1) + 1 + exponent.len(),
    } + usize::from(negative);
    ReadBudget::new(budget).check_output(width).map_err(|_| exceeded())?;
    budget.work(width)?;
    let digits: Vec<u8> = span.bytes().filter(|byte| *byte != b'.').collect();
    let mut output = String::with_capacity(width);
    if negative {
        output.push('-');
    }
    match plain {
        Some(value) if value >= 0 => {
            let integer = value as usize + 1;
            for (index, digit) in digits.iter().enumerate() {
                if index == integer {
                    output.push('.');
                }
                output.push(*digit as char);
            }
            for _ in count..integer {
                output.push('0');
            }
        }
        Some(value) => {
            output.push_str("0.");
            for _ in 0..(-value - 1) {
                output.push('0');
            }
            output.extend(digits.into_iter().map(char::from));
        }
        None => {
            output.push(digits[0] as char);
            if count > 1 {
                output.push('.');
                output.extend(digits[1..].iter().copied().map(char::from));
            }
            output.push('e');
            output.push_str(&exponent);
        }
    }
    Ok(output)
}

fn adjusted_exponent(source: &str, offset: i64, budget: &Budget) -> Result<String> {
    let negative = source.starts_with('-');
    let magnitude = source.trim_start_matches(['+', '-']).trim_start_matches('0');
    if magnitude.len() <= 18 {
        let value = if magnitude.is_empty() {
            0
        } else {
            magnitude.parse::<i64>().map_err(|_| exceeded())?
        };
        return Ok((if negative { -value } else { value } + offset).to_string());
    }
    // The offset is at most source length; a >18-digit magnitude cannot change sign.
    ReadBudget::new(budget)
        .check_output(magnitude.len() + 1)
        .map_err(|_| exceeded())?;
    let mut digits = magnitude.as_bytes().to_vec();
    let increment = if negative { -offset } else { offset };
    let mut amount = increment.unsigned_abs();
    for digit in digits.iter_mut().rev() {
        if amount == 0 {
            break;
        }
        let part = amount % 10;
        amount /= 10;
        if increment >= 0 {
            let sum = u64::from(*digit - b'0') + part;
            *digit = b'0' + (sum % 10) as u8;
            amount += sum / 10;
        } else {
            let value = i64::from(*digit - b'0') - part as i64;
            if value < 0 {
                *digit = b'0' + (value + 10) as u8;
                amount += 1;
            } else {
                *digit = b'0' + value as u8;
            }
        }
    }
    if amount > 0 {
        digits.insert(0, b'0' + amount as u8);
    }
    let leading = digits.iter().take_while(|digit| **digit == b'0').count();
    let mut output = String::with_capacity(digits.len() + usize::from(negative));
    if negative {
        output.push('-');
    }
    output.extend(digits[leading..].iter().copied().map(char::from));
    Ok(output)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::Limits;

    #[test]
    fn json_numeric_spellings_have_one_exact_canonical_form() {
        for (source, expected) in [
            ("1.0", "1"),
            ("1e0", "1"),
            ("-0.0", "0"),
            ("0.0000010", "0.000001"),
            ("0.0000001", "1e-7"),
            ("1000000000000000000000", "1e21"),
            ("123456789012345678901234567890.0", "1.2345678901234567890123456789e29"),
            ("1E+100", "1e100"),
        ] {
            let number = source.parse().unwrap();
            let mut budget = Budget::new(Limits::default()).unwrap();
            assert_eq!(canonical(&number, &mut budget).unwrap(), expected, "{source}");
        }
    }
}
