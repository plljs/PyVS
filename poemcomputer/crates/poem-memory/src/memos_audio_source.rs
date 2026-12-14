//! Bounded validation of canonical input_audio payloads (not waveform decoding).
use base64::Engine;
use serde_json::Value;
pub fn validate(part: &Value) -> Result<usize, String> {
    let audio = part["input_audio"]
        .as_object()
        .ok_or("input_audio must be an object")?;
    let data = audio
        .get("data")
        .and_then(Value::as_str)
        .ok_or("audio data must be base64 text")?;
    let format = audio.get("format").and_then(Value::as_str).unwrap_or("wav");
    const LIMIT: usize = 10 * 1024 * 1024;
    if data.len() > LIMIT.div_ceil(3) * 4 {
        return Err("audio payload exceeds 10 MiB".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| "invalid audio base64")?;
    if bytes.is_empty() || bytes.len() > LIMIT {
        return Err("audio payload empty or exceeds 10 MiB".into());
    }
    match format {
        "wav" => validate_wave(&bytes)?,
        "mp3" => {
            let id3 = bytes.len() >= 10 && bytes.starts_with(b"ID3");
            let frame = bytes.len() >= 4
                && bytes[0] == 0xff
                && bytes[1] & 0xe0 == 0xe0
                && bytes[1] & 0x18 != 0x08
                && bytes[1] & 0x06 != 0;
            if !id3 && !frame {
                return Err("audio bytes do not match MP3 header".into());
            }
        }
        _ => return Err("input audio format must be wav or mp3".into()),
    }
    Ok(bytes.len())
}
fn validate_wave(bytes: &[u8]) -> Result<(), String> {
    if bytes.len() < 12 || !bytes.starts_with(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err("audio bytes do not match WAV header".into());
    }
    let size = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let end = size
        .checked_add(8)
        .filter(|end| *end <= bytes.len() && *end >= 12)
        .ok_or("WAV declared size invalid")?;
    let mut offset = 12;
    let mut format = false;
    let mut data = false;
    while offset < end {
        if end - offset < 8 {
            return Err("WAV chunk header truncated".into());
        }
        let count = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap()) as usize;
        let start = offset + 8;
        let chunk_end = start
            .checked_add(count)
            .filter(|value| *value <= end)
            .ok_or("WAV chunk truncated")?;
        match &bytes[offset..offset + 4] {
            b"fmt " => {
                if count < 16 {
                    return Err("WAV format chunk truncated".into());
                }
                let channels = u16::from_le_bytes(bytes[start + 2..start + 4].try_into().unwrap());
                let rate = u32::from_le_bytes(bytes[start + 4..start + 8].try_into().unwrap());
                if channels == 0 || rate == 0 {
                    return Err("WAV channel/rate invalid".into());
                }
                format = true;
            }
            b"data" => {
                data |= count > 0;
            }
            _ => {}
        }
        offset = chunk_end
            .checked_add(count % 2)
            .filter(|value| *value <= end)
            .ok_or("WAV chunk padding truncated")?;
    }
    if !format || !data {
        return Err("WAV format/data chunk missing".into());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn valid_wave_and_bad_payloads_are_checked_without_mutation() {
        let wave = [
            82, 73, 70, 70, 38, 0, 0, 0, 87, 65, 86, 69, 102, 109, 116, 32, 16, 0, 0, 0, 1, 0, 1,
            0, 64, 31, 0, 0, 128, 62, 0, 0, 2, 0, 16, 0, 100, 97, 116, 97, 2, 0, 0, 0, 0, 0,
        ];
        let part = json!({"input_audio":{"format":"wav","data":base64::engine::general_purpose::STANDARD.encode(wave)}});
        assert_eq!(validate(&part).unwrap(), 46);
        for part in [
            json!({"input_audio":{"data":"!!!"}}),
            json!({"input_audio":{"data":"","format":"wav"}}),
            json!({"input_audio":{"data":"aGVsbG8=","format":"mp3"}}),
            json!({"input_audio":{"data":"aGVsbG8=","format":"ogg"}}),
        ] {
            assert!(validate(&part).is_err());
        }
        let mut corrupt = wave;
        corrupt[4] = 255;
        assert!(validate_wave(&corrupt).is_err());
    }
}
