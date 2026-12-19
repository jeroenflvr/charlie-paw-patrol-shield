//! Keeps the remote's state in the first sector of the NVS partition: the shield's button
//! actions and MAC address, and how far the message counter has been reserved.

use esp_bootloader_esp_idf::partitions::{
    self, DataPartitionSubType, PARTITION_TABLE_MAX_LEN, PartitionEntry, PartitionType,
};
use esp_hal::flash::Flash;

use crate::gestures::GESTURES;

const SECTOR_SIZE: u32 = 4096;
const MAGIC: [u8; 4] = *b"PPR1";
const NAME_LEN: usize = 16;
const LEN: usize = 4 + 8 + 1 + 6 + GESTURES * NAME_LEN + 1;

pub type Name = heapless::String<NAME_LEN>;

/// The shield's default actions, used until the remote has asked the shield for its own.
const DEFAULT_ACTIONS: [&str; GESTURES] =
    ["next", "previous", "chase", "on_off", "brightness", "none"];

#[derive(Clone, PartialEq)]
pub struct Stored {
    /// Counters below this may have been used.
    pub reserved: u64,
    pub shield: Option<[u8; 6]>,
    pub actions: [Name; GESTURES],
}

impl Default for Stored {
    fn default() -> Self {
        Self {
            reserved: 1,
            shield: None,
            actions: DEFAULT_ACTIONS.map(|a| Name::try_from(a).unwrap()),
        }
    }
}

impl Stored {
    fn encode(&self) -> [u8; LEN] {
        let mut out = [0u8; LEN];
        out[..4].copy_from_slice(&MAGIC);
        out[4..12].copy_from_slice(&self.reserved.to_le_bytes());
        if let Some(mac) = self.shield {
            out[12] = 1;
            out[13..19].copy_from_slice(&mac);
        }
        for (i, name) in self.actions.iter().enumerate() {
            let o = 19 + i * NAME_LEN;
            out[o..o + name.len()].copy_from_slice(name.as_bytes());
        }
        out[LEN - 1] = checksum(&out[..LEN - 1]);
        out
    }

    fn decode(bytes: &[u8; LEN]) -> Option<Self> {
        if bytes[..4] != MAGIC || bytes[LEN - 1] != checksum(&bytes[..LEN - 1]) {
            return None;
        }
        let mut stored = Self {
            reserved: u64::from_le_bytes(bytes[4..12].try_into().unwrap()),
            shield: (bytes[12] == 1).then(|| bytes[13..19].try_into().unwrap()),
            ..Self::default()
        };
        for (i, name) in stored.actions.iter_mut().enumerate() {
            let field = &bytes[19 + i * NAME_LEN..19 + (i + 1) * NAME_LEN];
            let len = field.iter().position(|&b| b == 0).unwrap_or(NAME_LEN);
            *name = Name::try_from(core::str::from_utf8(&field[..len]).ok()?).ok()?;
        }
        Some(stored)
    }
}

fn checksum(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0xA5u8, |acc, &b| acc.rotate_left(1) ^ b)
}

pub struct Storage {
    flash: Flash<'static, esp_hal::Blocking>,
    partition: PartitionEntry,
}

impl Storage {
    pub fn new(mut flash: Flash<'static, esp_hal::Blocking>) -> Option<Self> {
        let mut buffer = [0u8; PARTITION_TABLE_MAX_LEN];
        let table = partitions::read_partition_table(&mut flash, &mut buffer)
            .inspect_err(|e| log::error!("Cannot read the partition table: {e:?}"))
            .ok()?;
        let partition = table
            .find_partition(PartitionType::Data(DataPartitionSubType::Nvs))
            .ok()
            .flatten()?;
        Some(Self { flash, partition })
    }

    pub fn load(&mut self) -> Option<Stored> {
        let mut region = self.partition.as_flash_region(&mut self.flash).ok()?;
        let mut bytes = [0u8; LEN];
        region.read(0, &mut bytes).ok()?;
        Stored::decode(&bytes)
    }

    pub fn save(&mut self, stored: &Stored) -> bool {
        let Ok(mut region) = self.partition.as_flash_region(&mut self.flash) else {
            return false;
        };
        // Writes are padded to whole words.
        let mut padded = [0xffu8; LEN.next_multiple_of(4)];
        padded[..LEN].copy_from_slice(&stored.encode());
        let result = region
            .erase(0, SECTOR_SIZE)
            .and_then(|()| region.write(0, &padded));
        if let Err(e) = &result {
            log::error!("Saving to flash failed: {e:?}");
        }
        result.is_ok()
    }
}
