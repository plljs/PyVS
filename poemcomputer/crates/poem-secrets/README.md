# poem-secrets

Secret sanitization for logs and output.

## Purpose

Automatically redact sensitive information from strings before logging or displaying to users.

## Supported Secret Types

| Type | Pattern | Example |
|------|---------|---------|
| OpenAI API Keys | `sk-...` | `sk-proj-abc123...` |
| AWS Access Keys | `AKIA...` | `AKIAIOSFODNN7EXAMPLE` |
| Bearer Tokens | `Bearer ...` | `Bearer abc123...` |
| Private Keys | PEM format | RSA/EC/DSA keys |
| JWT Tokens | Three base64 segments | `eyJ...` |
| Generic Secrets | `secret=value` | Custom patterns |

## Usage

### Basic Usage

```rust
use poem_secrets::{SecretSanitizer, sanitize};

// Using convenience function
let sanitized = sanitize("API key: sk-1234567890");

// Using struct
let mut sanitizer = SecretSanitizer::new();
let mut text = "key: sk-1234567890".to_string();
sanitizer.sanitize(&mut text);
```

### Custom Patterns

```rust
let mut sanitizer = SecretSanitizer::new();
sanitizer.add_pattern(r"my-secret-\d+", "***CUSTOM***")?;

let mut text = "Found my-secret-12345".to_string();
sanitizer.sanitize(&mut text);
// Result: "Found ***CUSTOM***"
```

### Check for Secrets

```rust
let sanitizer = SecretSanitizer::new();

if sanitizer.contains_secrets(&text) {
    println!("Warning: text contains secrets");
}

let count = sanitizer.count_secrets(&text);
println!("Found {} secrets", count);
```

## Integration with Logging

```rust
use poem_secrets::sanitize;

fn log_info(message: &str) {
    tracing::info!("{}", sanitize(message));
}
```

## Performance

- Uses lazy_static for pre-compiled regex patterns
- O(n) complexity where n is input length
- Minimal allocations for sanitization

## Security

- Covers common secret formats
- Conservative matching to avoid false positives
- Does not store or transmit secrets

## License

MIT