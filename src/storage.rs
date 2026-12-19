//! Keeps the settings in the first sector of the NVS partition.
//!
//! The ESP-IDF NVS format is not used: nothing else on this device needs it.

use esp_bootloader_esp_idf::partitions::{
    self, DataPartitionSubType, PARTITION_TABLE_MAX_LEN, PartitionEntry, PartitionType,
};
use esp_hal::flash::Flash;

use crate::state::{ENCODED_LEN, Settings};

const SECTOR_SIZE: u32 = 4096;

pub struct Storage {
    flash: Flash<'static, esp_hal::Blocking>,
    partition: PartitionEntry,
}

impl Storage {
    pub fn new(mut flash: Flash<'static, esp_hal::Blocking>) -> Option<Self> {
        let mut buffer = [0u8; PARTITION_TABLE_MAX_LEN];
        let table = partitions::read_partition_table(&mut flash, &mut buffer)
            .inspect_err(|e| log::warn!("Cannot read the partition table: {e:?}"))
            .ok()?;
        let partition = table
            .find_partition(PartitionType::Data(DataPartitionSubType::Nvs))
            .ok()
            .flatten();
        let Some(partition) = partition else {
            log::warn!("No NVS partition; settings will not be saved");
            return None;
        };
        Some(Self { flash, partition })
    }

    pub fn load(&mut self) -> Option<Settings> {
        let mut region = self.partition.as_flash_region(&mut self.flash).ok()?;
        let mut bytes = [0u8; ENCODED_LEN];
        region.read(0, &mut bytes).ok()?;
        Settings::decode(&bytes)
    }

    pub fn save(&mut self, settings: &Settings) {
        let Ok(mut region) = self.partition.as_flash_region(&mut self.flash) else {
            return;
        };
        let mut current = [0u8; ENCODED_LEN];
        let encoded = settings.encode();
        if region.read(0, &mut current).is_ok() && current == encoded {
            return;
        }
        // Writes are padded to whole words.
        let mut padded = [0xffu8; ENCODED_LEN.next_multiple_of(4)];
        padded[..ENCODED_LEN].copy_from_slice(&encoded);
        let result = region
            .erase(0, SECTOR_SIZE)
            .and_then(|()| region.write(0, &padded));
        match result {
            Ok(()) => log::info!("Settings saved"),
            Err(e) => log::warn!("Saving settings failed: {e:?}"),
        }
    }
}
