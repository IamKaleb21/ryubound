//! Validation of a received 220-byte party slot: it must decrypt with a valid checksum and carry
//! the PID the partner announced.

use serde_json::Value;

use super::protocol::SLOT_LEN;

/// Validate raw slot bytes against the announced PID.
pub fn validate_received(
    bytes: &[u8],
    announced_pid: u32,
    tables: Option<&Value>,
) -> Result<(), String> {
    if bytes.len() != SLOT_LEN {
        return Err(format!(
            "a party slot is {SLOT_LEN} bytes, not {}",
            bytes.len()
        ));
    }
    let header = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if header != announced_pid {
        return Err(format!(
            "the Pokémon data carries PID 0x{header:08X}, not the announced PID 0x{announced_pid:08X}"
        ));
    }
    let hex = super::hex_encode(bytes);
    match ryu_core::port::party5::parse_mon5(hex, tables.cloned()) {
        Ok(Some(mon)) => {
            let pid = mon.get("pid").and_then(Value::as_u64);
            if pid == Some(u64::from(announced_pid)) {
                Ok(())
            } else {
                Err(format!(
                    "the Pokémon data decrypts to PID {pid:?}, not the announced PID 0x{announced_pid:08X}"
                ))
            }
        }
        Ok(None) => Err("the Pokémon data failed its checksum".to_string()),
        Err(err) => Err(format!("the Pokémon data could not be decoded: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trade::test_support::slot_bytes;

    #[test]
    fn a_valid_record_passes() {
        let bytes = slot_bytes(0x1234, 25);
        assert_eq!(validate_received(&bytes, 0x1234, None), Ok(()));
    }

    #[test]
    fn a_bad_checksum_is_refused() {
        let mut bytes = slot_bytes(0x1234, 25);
        bytes[100] ^= 0xff;
        let error = validate_received(&bytes, 0x1234, None).expect_err("bad checksum");
        assert!(error.contains("checksum"), "{error}");
    }

    #[test]
    fn a_wrong_pid_is_refused() {
        let bytes = slot_bytes(0x1234, 25);
        let error = validate_received(&bytes, 0x9999, None).expect_err("wrong PID");
        assert!(error.to_lowercase().contains("pid"), "{error}");
    }

    #[test]
    fn a_slot_of_the_wrong_length_is_refused() {
        assert!(validate_received(&[0u8; 10], 1, None).is_err());
    }
}
