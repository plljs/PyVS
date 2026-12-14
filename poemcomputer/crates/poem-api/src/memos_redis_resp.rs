//! Bounded Redis RESP2 codec for native MemOS limiter transport.
use std::io::BufRead;
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    Simple(String),
    Error(String),
    Integer(i64),
    Bulk(Option<Vec<u8>>),
    Array(Option<Vec<Reply>>),
}
pub fn command(parts: &[&[u8]]) -> Result<Vec<u8>, String> {
    if parts.is_empty() || parts.len() > 1024 {
        return Err("invalid Redis command arity".into());
    }
    let mut output = format!("*{}\r\n", parts.len()).into_bytes();
    for part in parts {
        if part.len() > 1024 * 1024 {
            return Err("Redis argument exceeds limit".into());
        }
        output.extend_from_slice(format!("${}\r\n", part.len()).as_bytes());
        output.extend_from_slice(part);
        output.extend_from_slice(b"\r\n");
        if output.len() > 4 * 1024 * 1024 {
            return Err("Redis command exceeds limit".into());
        }
    }
    Ok(output)
}
pub fn read_reply(reader: &mut impl BufRead) -> Result<Reply, String> {
    let mut budget = 4 * 1024 * 1024;
    parse(reader, 0, &mut budget, None)
}
/// Keep buffered plaintext decoding inside the same transport deadline.
pub fn read_reply_until(
    reader: &mut impl BufRead,
    deadline: std::time::Instant,
) -> Result<Reply, String> {
    let mut budget = 4 * 1024 * 1024;
    parse(reader, 0, &mut budget, Some(deadline))
}
fn check_deadline(deadline: Option<std::time::Instant>) -> Result<(), String> {
    if deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline) {
        return Err("Redis reply deadline exceeded".into());
    }
    Ok(())
}
fn parse(
    reader: &mut impl BufRead,
    depth: usize,
    budget: &mut usize,
    deadline: Option<std::time::Instant>,
) -> Result<Reply, String> {
    check_deadline(deadline)?;
    if depth > 16 {
        return Err("Redis reply nesting exceeds limit".into());
    }
    let mut line = Vec::new();
    loop {
        check_deadline(deadline)?;
        let mut byte = [0];
        reader
            .read_exact(&mut byte)
            .map_err(|_| "Redis reply ended unexpectedly")?;
        if *budget == 0 || line.len() > 64 * 1024 {
            return Err("Redis reply exceeds limit".into());
        }
        *budget -= 1;
        line.push(byte[0]);
        if line.ends_with(b"\r\n") {
            line.truncate(line.len() - 2);
            break;
        }
    }
    let (&prefix, tail) = line.split_first().ok_or("empty Redis reply")?;
    let text = std::str::from_utf8(tail).map_err(|_| "Redis header is not UTF-8")?;
    let integer = || {
        text.parse::<i64>()
            .map_err(|_| "invalid Redis integer".to_owned())
    };
    match prefix {
        b'+' => Ok(Reply::Simple(text.into())),
        b'-' => Ok(Reply::Error(text.into())),
        b':' => Ok(Reply::Integer(integer()?)),
        b'$' => {
            let length = integer()?;
            if length == -1 {
                return Ok(Reply::Bulk(None));
            }
            let length = usize::try_from(length).map_err(|_| "invalid Redis bulk length")?;
            let total = length.checked_add(2).ok_or("Redis length overflow")?;
            if total > *budget {
                return Err("Redis bulk exceeds limit".into());
            }
            *budget -= total;
            let mut bytes = vec![0; total];
            reader
                .read_exact(&mut bytes)
                .map_err(|_| "Redis bulk ended unexpectedly")?;
            check_deadline(deadline)?;
            if !bytes.ends_with(b"\r\n") {
                return Err("Redis bulk terminator missing".into());
            }
            bytes.truncate(length);
            Ok(Reply::Bulk(Some(bytes)))
        }
        b'*' => {
            let count = integer()?;
            if count == -1 {
                return Ok(Reply::Array(None));
            }
            let count = usize::try_from(count).map_err(|_| "invalid Redis array length")?;
            if count > 1024 || count > *budget {
                return Err("Redis array exceeds limit".into());
            }
            let mut values = Vec::new();
            for _ in 0..count {
                values.push(parse(reader, depth + 1, budget, deadline)?);
            }
            Ok(Reply::Array(Some(values)))
        }
        _ => Err("unsupported Redis reply prefix".into()),
    }
}
/// Validate only server admission tuples; malformed states never grant a permit.
pub fn admission(reply: Reply) -> Result<(bool, u64), String> {
    match reply {
        Reply::Array(Some(values)) if values.len() == 2 => {
            let mut values = values.into_iter();
            match (values.next(), values.next()) {
                (Some(Reply::Integer(1)), Some(Reply::Integer(0))) => Ok((true, 0)),
                (Some(Reply::Integer(0)), Some(Reply::Integer(wait))) if wait > 0 => {
                    Ok((false, wait as u64))
                }
                _ => Err("invalid Redis admission tuple".into()),
            }
        }
        _ => Err("invalid Redis admission response".into()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binary_command_and_script_reply_roundtrip() {
        assert_eq!(
            command(&[b"AUTH", b"a\r\nb"]).unwrap(),
            b"*2\r\n$4\r\nAUTH\r\n$4\r\na\r\nb\r\n"
        );
        assert_eq!(
            admission(read_reply(&mut &b"*2\r\n:1\r\n:0\r\n"[..]).unwrap()).unwrap(),
            (true, 0)
        );
        assert_eq!(
            admission(read_reply(&mut &b"*2\r\n:0\r\n:1234\r\n"[..]).unwrap()).unwrap(),
            (false, 1234)
        );
        assert_eq!(
            read_reply(&mut &b"$4\r\na\r\nb\r\n"[..]).unwrap(),
            Reply::Bulk(Some(b"a\r\nb".to_vec()))
        );
    }
    #[test]
    fn malformed_unbounded_and_invalid_admission_fail() {
        for bytes in [
            b"$99999999\r\n".as_slice(),
            b"*-2\r\n",
            b"*999999\r\n",
            b"$2\r\nx",
            b"?bad\r\n",
        ] {
            assert!(read_reply(&mut bytes.as_ref()).is_err());
        }
        for reply in [
            Reply::Error("failed".into()),
            Reply::Array(Some(vec![Reply::Integer(0), Reply::Integer(0)])),
            Reply::Array(Some(vec![Reply::Integer(1), Reply::Integer(8)])),
        ] {
            assert!(admission(reply).is_err());
        }
    }
}
