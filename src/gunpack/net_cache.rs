//! GZIP-compressed network synchronization cache (`NetworkGunPackCache`) with `256 KiB`
//! chunking and a strict `64 MiB` total payload limit.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};

use super::GunPackError;
use super::store::GunPackStore;

/// Size of each sync packet chunk (`256 KiB`).
pub const SYNC_CHUNK_SIZE: usize = 256 * 1024;

/// Maximum permitted compressed or decompressed sync payload size (`64 MiB`).
pub const MAX_SYNC_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;

/// Single chunk of a chunked gunpack network transfer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GunPackSyncChunk {
    pub transfer_id: u64,
    pub index: u32,
    pub total_chunks: u32,
    pub compressed_size: u32,
    pub uncompressed_size: u32,
    pub data: Vec<u8>,
}

/// Pre-serialized, GZIP-compressed snapshot of [`GunPackStore`] ready for player login sync.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkGunPackCache {
    pub compressed_bytes: Vec<u8>,
    pub uncompressed_size: usize,
}

impl NetworkGunPackCache {
    /// Serializes and GZIP-compresses `store`, enforcing [`MAX_SYNC_PAYLOAD_BYTES`].
    pub fn encode(store: &GunPackStore) -> Result<Self, GunPackError> {
        let raw = serde_json::to_vec(store)?;
        if raw.len() > MAX_SYNC_PAYLOAD_BYTES {
            return Err(GunPackError::SyncLimitExceeded(format!(
                "uncompressed gunpack cache ({} bytes) exceeds 64 MiB limit",
                raw.len()
            )));
        }

        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&raw)?;
        let compressed_bytes = encoder.finish()?;

        if compressed_bytes.len() > MAX_SYNC_PAYLOAD_BYTES {
            return Err(GunPackError::SyncLimitExceeded(format!(
                "compressed gunpack cache ({} bytes) exceeds 64 MiB limit",
                compressed_bytes.len()
            )));
        }

        Ok(Self {
            compressed_bytes,
            uncompressed_size: raw.len(),
        })
    }

    /// Decompresses and deserializes the cache into a [`GunPackStore`], enforcing
    /// [`MAX_SYNC_PAYLOAD_BYTES`] against gzip bombs.
    pub fn decode(&self) -> Result<GunPackStore, GunPackError> {
        if self.compressed_bytes.len() > MAX_SYNC_PAYLOAD_BYTES {
            return Err(GunPackError::SyncLimitExceeded(format!(
                "compressed gunpack cache ({} bytes) exceeds 64 MiB limit",
                self.compressed_bytes.len()
            )));
        }

        let decoder = GzDecoder::new(self.compressed_bytes.as_slice());
        let mut bounded = decoder.take((MAX_SYNC_PAYLOAD_BYTES as u64) + 1);
        let mut raw = Vec::with_capacity(self.uncompressed_size.min(MAX_SYNC_PAYLOAD_BYTES));
        bounded.read_to_end(&mut raw)?;

        if raw.len() > MAX_SYNC_PAYLOAD_BYTES {
            return Err(GunPackError::SyncLimitExceeded(
                "decompressed gunpack cache exceeds 64 MiB limit".to_owned(),
            ));
        }

        Ok(serde_json::from_slice(&raw)?)
    }

    /// Splits the compressed payload into `256 KiB` chunks for `GunPackSyncPart` packets.
    pub fn split_chunks(&self, transfer_id: u64) -> Vec<GunPackSyncChunk> {
        let compressed_size = self.compressed_bytes.len() as u32;
        let uncompressed_size = self.uncompressed_size as u32;

        if self.compressed_bytes.is_empty() {
            return vec![GunPackSyncChunk {
                transfer_id,
                index: 0,
                total_chunks: 1,
                compressed_size: 0,
                uncompressed_size,
                data: Vec::new(),
            }];
        }

        let total_chunks = self.compressed_bytes.len().div_ceil(SYNC_CHUNK_SIZE) as u32;
        self.compressed_bytes
            .chunks(SYNC_CHUNK_SIZE)
            .enumerate()
            .map(|(idx, slice)| GunPackSyncChunk {
                transfer_id,
                index: idx as u32,
                total_chunks,
                compressed_size,
                uncompressed_size,
                data: slice.to_vec(),
            })
            .collect()
    }

    /// Reassembles an ordered or unordered slice of [`GunPackSyncChunk`] into a cache.
    pub fn reassemble_chunks(chunks: &[GunPackSyncChunk]) -> Result<Self, GunPackError> {
        let first = chunks.first().ok_or_else(|| {
            GunPackError::SyncLimitExceeded("cannot reassemble empty chunk list".to_owned())
        })?;
        let transfer_id = first.transfer_id;
        let total_chunks = first.total_chunks as usize;
        let expected_compressed = first.compressed_size as usize;
        let uncompressed_size = first.uncompressed_size as usize;

        if total_chunks == 0 || chunks.len() != total_chunks {
            return Err(GunPackError::SyncLimitExceeded(format!(
                "expected {total_chunks} chunks, received {}",
                chunks.len()
            )));
        }
        if expected_compressed > MAX_SYNC_PAYLOAD_BYTES
            || uncompressed_size > MAX_SYNC_PAYLOAD_BYTES
        {
            return Err(GunPackError::SyncLimitExceeded(
                "chunk header exceeds 64 MiB limit".to_owned(),
            ));
        }

        let mut ordered: Vec<Option<&[u8]>> = vec![None; total_chunks];
        for chunk in chunks {
            if chunk.transfer_id != transfer_id || chunk.total_chunks as usize != total_chunks {
                return Err(GunPackError::SyncLimitExceeded(
                    "mismatched transfer_id or total_chunks".to_owned(),
                ));
            }
            let idx = chunk.index as usize;
            if idx >= total_chunks || ordered[idx].is_some() {
                return Err(GunPackError::SyncLimitExceeded(format!(
                    "invalid or duplicate chunk index {idx}"
                )));
            }
            ordered[idx] = Some(&chunk.data);
        }

        let mut compressed_bytes = Vec::with_capacity(expected_compressed);
        for slot in ordered {
            let slice = slot.ok_or_else(|| {
                GunPackError::SyncLimitExceeded("missing chunk in transfer".to_owned())
            })?;
            if compressed_bytes.len() + slice.len() > MAX_SYNC_PAYLOAD_BYTES {
                return Err(GunPackError::SyncLimitExceeded(
                    "reassembled chunks exceed 64 MiB limit".to_owned(),
                ));
            }
            compressed_bytes.extend_from_slice(slice);
        }

        if compressed_bytes.len() != expected_compressed {
            return Err(GunPackError::SyncLimitExceeded(format!(
                "compressed size mismatch: expected {expected_compressed}, got {}",
                compressed_bytes.len()
            )));
        }

        Ok(Self {
            compressed_bytes,
            uncompressed_size,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gunpack::item_data::AmmoIndex;
    use crate::gunpack::store::SharedGunPackStore;
    use crate::gunpack::ResourceId;

    #[test]
    fn round_trip_network_cache_and_chunk_reassembly() {
        let mut store = GunPackStore::default();
        store.ammo_index.insert(
            ResourceId::parse("tacz:762x39").unwrap(),
            AmmoIndex {
                name: "tacz.ammo.762x39.name".into(),
                display: ResourceId::parse("tacz:762x39_display").unwrap(),
                stack_size: 60,
                sort: 1,
            },
        );
        store.scripts.insert(
            ResourceId::parse("tacz:demo_logic").unwrap(),
            "return { value = 42 }".into(),
        );

        let cache = store.to_network_cache().unwrap();
        assert!(!cache.compressed_bytes.is_empty());

        let mut chunks = cache.split_chunks(99);
        assert_eq!(chunks.len(), 1);
        chunks.reverse();

        let reassembled = NetworkGunPackCache::reassemble_chunks(&chunks).unwrap();
        let restored = GunPackStore::from_network_cache(&reassembled).unwrap();
        assert_eq!(restored, store);

        let shared = SharedGunPackStore::default();
        shared.swap(restored);
        assert_eq!(shared.snapshot().ammo_index.len(), 1);
    }

    #[test]
    fn rejects_payload_exceeding_64_mib_limit() {
        let oversized = GunPackSyncChunk {
            transfer_id: 1,
            index: 0,
            total_chunks: 1,
            compressed_size: (MAX_SYNC_PAYLOAD_BYTES as u32) + 1,
            uncompressed_size: (MAX_SYNC_PAYLOAD_BYTES as u32) + 1,
            data: vec![0u8; 16],
        };
        assert!(matches!(
            NetworkGunPackCache::reassemble_chunks(&[oversized]),
            Err(GunPackError::SyncLimitExceeded(_))
        ));
    }
}
