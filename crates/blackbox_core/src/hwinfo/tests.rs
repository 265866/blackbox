use std::time::{Duration, SystemTime};

use super::{Hwinfo, HwinfoError};
use crate::unit::Unit;

const POLL: u64 = 1_750_000_000;

fn now() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(POLL)
}

fn word(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn sensor(id: u32, instance: u32, name: &str) -> [u8; 392] {
    let mut bytes = [0; 392];
    word(&mut bytes, 0, id);
    word(&mut bytes, 4, instance);
    bytes[8..8 + name.len()].copy_from_slice(name.as_bytes());
    bytes[136..145].copy_from_slice(b"User name");
    bytes
}

fn row(index: u32, id: u32, kind: u32, label: &str, unit: &[u8], value: f64) -> [u8; 460] {
    let mut bytes = [0; 460];
    word(&mut bytes, 0, kind);
    word(&mut bytes, 4, index);
    word(&mut bytes, 8, id);
    bytes[12..12 + label.len()].copy_from_slice(label.as_bytes());
    bytes[140..150].copy_from_slice(b"User label");
    bytes[268..268 + unit.len()].copy_from_slice(unit);
    bytes[284..292].copy_from_slice(&value.to_le_bytes());
    bytes
}

/// A synthetic version 2, revision 1 snapshot with padding before the readings.
fn snapshot(groups: &[[u8; 392]], rows: &[[u8; 460]]) -> Vec<u8> {
    let mut bytes = vec![0; 48];
    bytes[..4].copy_from_slice(b"HWiS");
    word(&mut bytes, 4, 2);
    word(&mut bytes, 8, 1);
    bytes[12..20].copy_from_slice(&POLL.to_le_bytes());
    word(&mut bytes, 20, 48);
    word(&mut bytes, 24, 392);
    word(&mut bytes, 28, u32::try_from(groups.len()).unwrap());
    word(
        &mut bytes,
        32,
        64 + 392 * u32::try_from(groups.len()).unwrap(),
    );
    word(&mut bytes, 36, 460);
    word(&mut bytes, 40, u32::try_from(rows.len()).unwrap());
    word(&mut bytes, 44, 2000);
    bytes.extend_from_slice(groups.as_flattened());
    bytes.extend_from_slice(&[0; 16]);
    bytes.extend_from_slice(rows.as_flattened());
    bytes
}

#[test]
fn board_controller_and_cooling_channels_keep_their_original_labels_and_units() {
    let bytes = snapshot(
        &[
            sensor(0x41, 0, "GIGABYTE X870E (ITE IT8689E)"),
            sensor(0x42, 2, "ASUS EC"),
            sensor(0x43, 0, "Renesas RAA229004"),
            sensor(0x44, 1, "Corsair Commander PRO"),
        ],
        &[
            row(0, 12, 2, "+12V", b"V", 12.125),
            row(1, 3, 1, "VRM MOS", b"\xb0C", 54.5),
            row(2, 7, 2, "VR VOUT", b"V", 1.125),
            row(3, 9, 3, "Fan #2", b"RPM", 0.0),
        ],
    );
    assert_eq!(Hwinfo::snapshot_len(&bytes[..44]), Ok(bytes.len()));
    let board = Hwinfo::discover(&bytes, now()).unwrap();
    let channels = board.channels();
    assert_eq!(channels.len(), 4);
    assert_eq!(
        channels[0].key,
        "board.hwinfo.gigabyte_x870e_ite_it8689e.12v.41.0.c.voltage"
    );
    assert_eq!(
        channels[1].key,
        "board.hwinfo.asus_ec.vrm_mos.42.2.3.temperature"
    );
    assert_eq!(channels[1].unit, Unit::Celsius);
    assert_eq!(
        channels[2].key,
        "board.hwinfo.renesas_raa229004.vr_vout.43.0.7.voltage"
    );
    assert_eq!(channels[2].unit, Unit::Volts);
    assert_eq!(
        channels[3].key,
        "board.hwinfo.corsair_commander_pro.fan_2.44.1.9.rpm"
    );
    assert_eq!(channels[3].unit, Unit::Rpm);
    let mut values = [None; 4];
    board.sample(&bytes, now(), &mut values).unwrap();
    assert_eq!(values, [Some(12.125), Some(54.5), Some(1.125), Some(0.0)]);
}

#[test]
fn explicit_voltage_regulator_and_utf8_units_work_across_display_settings() {
    let groups = [sensor(5, 0, "CPU VRM"), sensor(6, 0, "CPU [#0]: Enhanced")];
    let mut fahrenheit = row(0, 1, 1, "MOS", b"?F", 149.0);
    fahrenheit[444..447].copy_from_slice(b"\xc2\xb0F");
    let initial = snapshot(
        &groups,
        &[fahrenheit, row(1, 1, 2, "VR VOUT", b"mV", 1125.0)],
    );
    let board = Hwinfo::discover(&initial, now()).unwrap();
    let mut values = [None; 2];
    board.sample(&initial, now(), &mut values).unwrap();
    assert_eq!(values, [Some(65.0), Some(1.125)]);
    let updated = snapshot(
        &groups,
        &[
            row(0, 1, 1, "MOS", b"\xb0C", 60.0),
            row(1, 1, 2, "VR VOUT", b"V", 1.25),
        ],
    );
    board.sample(&updated, now(), &mut values).unwrap();
    assert_eq!(values, [Some(60.0), Some(1.25)]);
}

#[test]
fn a_shortened_or_normalized_display_key_cannot_hide_a_sensor_change() {
    let prefix = "Long controller description shared across two devices in a group";
    let make = |group: &str, label: &str| {
        snapshot(&[sensor(7, 1, group)], &[row(0, 3, 2, label, b"V", 1.25)])
    };
    let original = make(prefix, "Rail + input");
    let reader = Hwinfo::discover(&original, now()).unwrap();
    assert_eq!(reader.channels().len(), 1);
    for replacement in [
        make(&format!("{prefix} B"), "Rail + input"),
        make(prefix, "Rail - input"),
    ] {
        let mut values = [Some(1.25)];
        assert_eq!(
            reader.sample(&replacement, now(), &mut values),
            Err(HwinfoError::Missing)
        );
        assert_eq!(values, [None]);
    }
}

#[test]
fn reordered_tables_and_missing_or_replaced_channels_cannot_swap_fans() {
    let first = sensor(0x80, 0, "USB fan controller");
    let second = sensor(0x80, 1, "USB fan controller");
    let fan = |index, value| row(index, 1, 3, "Fan", b"rpm", value);
    let bytes = snapshot(&[first, second], &[fan(1, 800.0), fan(0, 1200.0)]);
    let board = Hwinfo::discover(&bytes, now()).unwrap();
    assert_ne!(board.channels()[0].id, board.channels()[1].id);
    let mut values = [None; 2];
    let reordered = snapshot(&[second, first], &[fan(1, 1250.0), fan(0, 950.0)]);
    board.sample(&reordered, now(), &mut values).unwrap();
    assert_eq!(values, [Some(1250.0), Some(950.0)]);
    let changed = snapshot(
        &[first, second],
        &[row(0, 1, 2, "Fan", b"V", 5.0), fan(1, 900.0)],
    );
    board.sample(&changed, now(), &mut values).unwrap();
    assert_eq!(values, [None, Some(900.0)]);
    let relabeled = snapshot(
        &[first, second],
        &[fan(0, 700.0), row(1, 1, 3, "Pump", b"RPM", 3100.0)],
    );
    board.sample(&relabeled, now(), &mut values).unwrap();
    assert_eq!(values, [Some(700.0), None]);
    let missing = snapshot(&[first], &[]);
    assert_eq!(
        board.sample(&missing, now(), &mut values),
        Err(HwinfoError::Missing)
    );
    assert_eq!(values, [None, None]);
}

#[test]
fn invalid_neighbors_leave_only_the_valid_board_measurement() {
    let mut invalid_name = row(0, 9, 1, "Board", b"C", 40.0);
    invalid_name[12..140].fill(b'A');
    let bytes = snapshot(
        &[
            sensor(5, 0, "ASRock (Nuvoton NCT6798D)"),
            sensor(6, 0, "GPU [#0]: Radeon"),
            sensor(7, 0, "CPU [#1]"),
            sensor(8, 0, "S.M.A.R.T.: Disk"),
        ],
        &[
            row(0, 1, 2, "VIN4", b"V", 1.5),
            row(0, 2, 2, "VIN5", b"RPM", 1.5),
            row(0, 3, 1, "T_Sensor", b"C", f64::NAN),
            row(0, 4, 3, "Fan", b"RPM", -5.0),
            row(0, 5, 8, "Other", b"V", 1.0),
            row(u32::MAX, 6, 1, "Unknown", b"C", 67.0),
            row(0, 7, 2, "V\nIN", b"V", 3.3),
            row(0, 8, 2, "Unknown", b"V", f64::INFINITY),
            invalid_name,
            row(1, 1, 3, "Fan", b"RPM", 2000.0),
            row(2, 1, 1, "Package", b"C", 78.0),
            row(3, 1, 1, "Drive", b"C", 38.0),
            row(0, 10, 1, "GPU VRM", b"C", 45.0),
        ],
    );
    let board = Hwinfo::discover(&bytes, now()).unwrap();
    assert_eq!(board.channels().len(), 1);
    assert_eq!(
        board.channels()[0].key,
        "board.hwinfo.asrock_nuvoton_nct6798d.vin4.5.0.1.voltage"
    );
}

#[test]
fn old_layout_has_no_polling_period_or_utf8_fields() {
    let mut bytes = snapshot(&[], &[]);
    bytes.truncate(44);
    word(&mut bytes, 4, 1);
    word(&mut bytes, 8, 0);
    word(&mut bytes, 20, 44);
    word(&mut bytes, 24, 264);
    word(&mut bytes, 28, 1);
    word(&mut bytes, 32, 308);
    word(&mut bytes, 36, 316);
    word(&mut bytes, 40, 1);
    bytes.extend_from_slice(&sensor(1, 0, "ACPI Thermal Zone")[..264]);
    bytes.extend_from_slice(&row(0, 2, 1, "Zone 1", b"\xb0C", 38.0)[..316]);
    let board = Hwinfo::discover(&bytes, now()).unwrap();
    let mut values = [None];
    board.sample(&bytes, now(), &mut values).unwrap();
    assert_eq!(values, [Some(38.0)]);
}

#[test]
fn rejects_truncated_overlapping_oversized_or_ambiguous_tables() {
    let groups = [sensor(1, 0, "EC")];
    let fan = row(0, 1, 3, "CPU Fan", b"RPM", 800.0);
    let page = snapshot(&groups, &[fan]);
    for len in 0..page.len() {
        assert!(
            Hwinfo::discover(&page[..len], now()).is_err(),
            "length {len}"
        );
    }
    for (offset, value) in [
        (4, 3),
        (20, 44),
        (24, 391),
        (28, u32::MAX),
        (32, 430),
        (36, 459),
        (40, 20_000),
    ] {
        let mut bad = page.clone();
        word(&mut bad, offset, value);
        assert_eq!(Hwinfo::snapshot_len(&bad[..44]), Err(HwinfoError::Layout));
    }
    let duplicate = snapshot(&groups, &[fan, fan]);
    assert_eq!(
        Hwinfo::discover(&duplicate, now()).unwrap_err(),
        HwinfoError::Duplicate
    );
}

#[test]
fn inactive_future_and_stalled_producers_are_unavailable() {
    let mut page = snapshot(&[sensor(1, 0, "EC")], &[row(0, 1, 1, "Board", b"C", 40.0)]);
    for age in [-1, 11] {
        let check =
            SystemTime::UNIX_EPOCH + Duration::from_secs(POLL.checked_add_signed(age).unwrap());
        assert_eq!(
            Hwinfo::discover(&page, check).unwrap_err(),
            HwinfoError::Stale
        );
    }
    word(&mut page, 44, 5000);
    let board = Hwinfo::discover(&page, now()).unwrap();
    let mut values = [None];
    board
        .sample(&page, now() + Duration::from_secs(15), &mut values)
        .unwrap();
    assert_eq!(values, [Some(40.0)]);
    assert_eq!(
        board.sample(&page, now() + Duration::from_secs(16), &mut [None]),
        Err(HwinfoError::Stale)
    );
    word(&mut page, 44, u32::MAX);
    assert_eq!(
        Hwinfo::discover(&page, now() + Duration::from_secs(61)).unwrap_err(),
        HwinfoError::Stale
    );
    let inactive = u32::from_be_bytes(*b"DEAD").to_le_bytes();
    for signature in [&inactive, b"DEAD", b"junk"] {
        page[..4].copy_from_slice(signature);
        assert_eq!(Hwinfo::snapshot_len(&page), Err(HwinfoError::Inactive));
    }
}
