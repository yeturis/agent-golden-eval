use serde_json::{Map, Value};

const SECRET_KEYS: &[&str] = &[
    "token",
    "secret",
    "password",
    "credential",
    "authorization",
    "api_key",
    "apikey",
    "access_key",
    "private_key",
    "cookie",
    "session_id",
    "connection_string",
];
const IDENTIFIER_KEYS: &[&str] = &[
    "email",
    "phone",
    "address",
    "customer_id",
    "tenant_id",
    "account_id",
    "user_id",
    "object_id",
    "subscription_id",
    "enduser.id",
    "principal",
    "trace_id",
    "span_id",
    "ssn",
    "national_id",
    "passport",
    "date_of_birth",
    "ip_address",
];

pub fn redact_value(value: &mut Value) {
    match value {
        Value::Object(object) => redact_object(object),
        Value::Array(values) => values.iter_mut().for_each(redact_value),
        Value::String(text) => redact_inline(text),
        _ => {}
    }
}

fn redact_object(object: &mut Map<String, Value>) {
    for (key, value) in object {
        let normalized = key.to_ascii_lowercase().replace('-', "_");
        let sensitive = SECRET_KEYS
            .iter()
            .any(|candidate| normalized.contains(candidate))
            || IDENTIFIER_KEYS
                .iter()
                .any(|candidate| normalized.contains(candidate));
        if sensitive {
            *value = replacement(value);
        } else {
            redact_value(value);
        }
    }
}

fn replacement(value: &Value) -> Value {
    match value {
        Value::Null => Value::Null,
        Value::Bool(_) => Value::Bool(false),
        Value::Number(_) => Value::Number(0.into()),
        Value::String(_) => Value::String("[REDACTED]".into()),
        Value::Array(values) => Value::Array(values.iter().map(replacement).collect()),
        Value::Object(values) => Value::Object(
            values
                .iter()
                .map(|(key, item)| (key.clone(), replacement(item)))
                .collect(),
        ),
    }
}

fn redact_inline(text: &mut String) {
    for (start, end) in email_ranges(text).into_iter().rev() {
        text.replace_range(start..end, "[REDACTED_EMAIL]");
    }
    for (start, end) in token_ranges(text).into_iter().rev() {
        text.replace_range(start..end, "[REDACTED_TOKEN]");
    }
    for (start, end) in ipv4_ranges(text).into_iter().rev() {
        text.replace_range(start..end, "[REDACTED_IP]");
    }
    for (start, end) in phone_ranges(text).into_iter().rev() {
        text.replace_range(start..end, "[REDACTED_PHONE]");
    }
}

fn email_ranges(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    for (at, byte) in bytes.iter().enumerate() {
        if *byte != b'@' || at == 0 || at + 1 >= bytes.len() {
            continue;
        }
        let mut start = at;
        while start > 0
            && (bytes[start - 1].is_ascii_alphanumeric()
                || matches!(bytes[start - 1], b'.' | b'_' | b'+' | b'-' | b'%'))
        {
            start -= 1;
        }
        let mut end = at + 1;
        while end < bytes.len()
            && (bytes[end].is_ascii_alphanumeric() || matches!(bytes[end], b'.' | b'-'))
        {
            end += 1;
        }
        let domain = &text[at + 1..end];
        if start < at
            && domain.contains('.')
            && !domain.starts_with('.')
            && !domain.ends_with('.')
            && domain.split('.').all(|label| {
                !label.is_empty()
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            })
        {
            ranges.push((start, end));
        }
    }
    ranges
}

fn token_ranges(text: &str) -> Vec<(usize, usize)> {
    let lower = text.to_ascii_lowercase();
    let markers = [
        "bearer ",
        "sk-",
        "ghp_",
        "pat=",
        "token=",
        "api_key=",
        "password=",
        "sk_live_",
        "sk_test_",
    ];
    let mut ranges = Vec::new();
    let mut search_from = 0;
    while search_from < text.len() {
        let Some((marker, start)) = markers
            .iter()
            .filter_map(|marker| {
                lower[search_from..]
                    .find(marker)
                    .map(|offset| (*marker, search_from + offset))
            })
            .min_by_key(|(_, position)| *position)
        else {
            break;
        };
        let token_start = if marker == "bearer " {
            start + marker.len()
        } else {
            start
        };
        let value_start = start + marker.len();
        let quoted_end = text.as_bytes().get(value_start).and_then(|quote| {
            matches!(quote, b'"' | b'\'')
                .then(|| {
                    text[value_start + 1..]
                        .find(*quote as char)
                        .map(|offset| value_start + offset + 2)
                })
                .flatten()
        });
        let end = quoted_end.unwrap_or_else(|| {
            text[token_start..]
                .find(|character: char| {
                    character.is_whitespace()
                        || matches!(character, ',' | ';' | ']' | '}' | ')' | '"' | '\'' | '.')
                })
                .map_or(text.len(), |offset| token_start + offset)
        });
        if end > start {
            ranges.push((start, end));
        }
        search_from = end.max(start + marker.len());
    }
    ranges
}

fn phone_ranges(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        if !bytes[start].is_ascii_digit()
            && !(bytes[start] == b'+' && bytes.get(start + 1).is_some_and(u8::is_ascii_digit))
        {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < bytes.len()
            && (bytes[end].is_ascii_digit()
                || matches!(bytes[end], b' ' | b'-' | b'(' | b')' | b'.' | b'+'))
        {
            end += 1;
        }
        while end > start && !bytes[end - 1].is_ascii_digit() {
            end -= 1;
        }
        let digits = bytes[start..end]
            .iter()
            .filter(|byte| byte.is_ascii_digit())
            .count();
        let candidate = &bytes[start..end];
        let looks_like_iso_date = candidate.len() == 10
            && candidate[4] == b'-'
            && candidate[7] == b'-'
            && candidate
                .iter()
                .enumerate()
                .all(|(index, byte)| matches!(index, 4 | 7) || byte.is_ascii_digit());
        if (7..=15).contains(&digits) && !looks_like_iso_date {
            let before_is_word = start > 0 && bytes[start - 1].is_ascii_alphanumeric();
            let after_is_word = end < bytes.len() && bytes[end].is_ascii_alphanumeric();
            if !before_is_word && !after_is_word {
                ranges.push((start, end));
            }
        }
        start = end.max(start + 1);
    }
    ranges
}

fn ipv4_ranges(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        if !bytes[start].is_ascii_digit() {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < bytes.len() && (bytes[end].is_ascii_digit() || bytes[end] == b'.') {
            end += 1;
        }
        let octets = text[start..end].split('.').collect::<Vec<_>>();
        let before_is_word = start > 0 && bytes[start - 1].is_ascii_alphanumeric();
        let after_is_word = end < bytes.len() && bytes[end].is_ascii_alphanumeric();
        if !before_is_word
            && !after_is_word
            && octets.len() == 4
            && octets
                .iter()
                .all(|octet| !octet.is_empty() && octet.parse::<u8>().is_ok())
        {
            ranges.push((start, end));
        }
        start = end.max(start + 1);
    }
    ranges
}

pub(crate) fn redact_identifier(text: &mut String) {
    redact_inline(text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_keys_and_preserves_json_types() {
        let mut value = serde_json::json!({
            "password": "secret", "customer_id": 42, "enabled": true,
            "nested": {"api-key": "abc"}
        });
        redact_value(&mut value);
        assert_eq!(value["password"], "[REDACTED]");
        assert_eq!(value["customer_id"], 0);
        assert_eq!(value["enabled"], true);
        assert_eq!(value["nested"]["api-key"], "[REDACTED]");
    }

    #[test]
    fn preserves_nested_sensitive_container_types() {
        let mut value =
            serde_json::json!({"credentials": {"token": "a", "id": 4}, "tokens": ["a"]});
        redact_value(&mut value);
        assert!(value["credentials"].is_object());
        assert_eq!(value["credentials"]["token"], "[REDACTED]");
        assert_eq!(value["credentials"]["id"], 0);
        assert!(value["tokens"].is_array());
    }

    #[test]
    fn redacts_tokens_in_text() {
        let mut value =
            Value::String("contact a@b.com using Bearer abc123 and token=second".into());
        redact_value(&mut value);
        assert_eq!(
            value,
            "contact [REDACTED_EMAIL] using [REDACTED_TOKEN] and [REDACTED_TOKEN]"
        );
    }

    #[test]
    fn redacts_inline_phone_patterns_and_preserves_string_type() {
        let mut value =
            Value::String("call +1 (425) 555-0100 or 425.555.0199; amount 12.50".into());
        redact_value(&mut value);
        assert!(value.is_string());
        assert_eq!(
            value,
            "call [REDACTED_PHONE] or [REDACTED_PHONE]; amount 12.50"
        );
    }

    #[test]
    fn preserves_punctuation_and_iso_dates_while_redacting_pii() {
        let mut value = Value::String(
            "(person@example.com) token=\"secret\". from 192.168.1.10 on 2026-12-17".into(),
        );
        redact_value(&mut value);
        assert_eq!(
            value,
            "([REDACTED_EMAIL]) [REDACTED_TOKEN]. from [REDACTED_IP] on 2026-12-17"
        );
    }
}
