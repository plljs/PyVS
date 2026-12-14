//! Native local safetensors reader, including HF sharded weight indices.
use crate::memos_hf_cache::{DType, Tensor};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Descriptor {
    dtype: String,
    shape: Vec<usize>,
    data_offsets: [u64; 2],
}
struct Shard {
    path: PathBuf,
    data_start: u64,
    tensors: BTreeMap<String, Descriptor>,
}
impl Shard {
    fn open(path: PathBuf) -> Result<Self, String> {
        let mut file = std::fs::File::open(&path).map_err(|error| error.to_string())?;
        let file_size = file.metadata().map_err(|error| error.to_string())?.len();
        let mut length = [0u8; 8];
        file.read_exact(&mut length)
            .map_err(|error| error.to_string())?;
        let header_size = u64::from_le_bytes(length);
        if header_size == 0 || header_size > 100_000_000 {
            return Err("invalid safetensors header size".into());
        }
        let data_start = header_size
            .checked_add(8)
            .filter(|start| *start <= file_size)
            .ok_or("truncated safetensors header")?;
        let mut header =
            vec![0; usize::try_from(header_size).map_err(|_| "safetensors header too large")?];
        file.read_exact(&mut header)
            .map_err(|error| error.to_string())?;
        let mut values: BTreeMap<String, serde_json::Value> =
            serde_json::from_slice(&header).map_err(|error| error.to_string())?;
        values.remove("__metadata__");
        let tensors = values
            .into_iter()
            .map(|(name, value)| {
                let descriptor: Descriptor =
                    serde_json::from_value(value).map_err(|error| error.to_string())?;
                let [start, end] = descriptor.data_offsets;
                if start > end || end > file_size - data_start {
                    return Err("safetensors tensor offsets out of range".into());
                }
                Ok((name, descriptor))
            })
            .collect::<Result<BTreeMap<_, _>, String>>()?;
        let mut ranges = tensors
            .values()
            .map(|descriptor| descriptor.data_offsets)
            .collect::<Vec<_>>();
        ranges.sort_unstable();
        let mut previous = 0;
        for [start, end] in ranges {
            if start < previous {
                return Err("overlapping safetensors tensor offsets".into());
            }
            previous = end;
        }
        Ok(Self {
            path,
            data_start,
            tensors,
        })
    }
    fn tensor(&self, name: &str) -> Result<Tensor, String> {
        let descriptor = self
            .tensors
            .get(name)
            .ok_or_else(|| format!("missing HF weight {name}"))?;
        let dtype = match descriptor.dtype.as_str() {
            "F16" => DType::F16,
            "BF16" => DType::BF16,
            "F32" => DType::F32,
            "F64" => DType::F64,
            dtype => return Err(format!("unsupported HF weight dtype {dtype}")),
        };
        let [start, end] = descriptor.data_offsets;
        let length =
            usize::try_from(end - start).map_err(|_| "HF weight size exceeds address space")?;
        let mut data = Vec::new();
        data.try_reserve_exact(length)
            .map_err(|_| "HF weight allocation failed")?;
        data.resize(length, 0);
        let mut file = std::fs::File::open(&self.path).map_err(|error| error.to_string())?;
        file.seek(SeekFrom::Start(self.data_start + start))
            .map_err(|error| error.to_string())?;
        file.read_exact(&mut data)
            .map_err(|error| error.to_string())?;
        // Norm/bias vectors use [1, width] in the shared tensor container.
        let mut shape = descriptor.shape.clone();
        if shape.len() == 1 {
            shape.insert(0, 1);
        }
        let tensor = Tensor { dtype, shape, data };
        tensor.validate()?;
        Ok(tensor)
    }
}

pub struct Weights {
    shards: BTreeMap<String, Shard>,
    locations: BTreeMap<String, String>,
}
impl Weights {
    /// Caller must authorize reading the model directory before invoking this.
    pub fn open(directory: &Path) -> Result<Self, String> {
        let index = directory.join("model.safetensors.index.json");
        let locations = if index.is_file() {
            #[derive(Deserialize)]
            struct Index {
                weight_map: BTreeMap<String, String>,
            }
            let file = std::fs::File::open(index).map_err(|error| error.to_string())?;
            serde_json::from_reader::<_, Index>(file)
                .map_err(|error| error.to_string())?
                .weight_map
        } else {
            let shard = Shard::open(directory.join("model.safetensors"))?;
            let locations = shard
                .tensors
                .keys()
                .map(|name| (name.clone(), "model.safetensors".into()))
                .collect();
            return Ok(Self {
                shards: BTreeMap::from([("model.safetensors".into(), shard)]),
                locations,
            });
        };
        if locations.is_empty() {
            return Err("HF weight index is empty".into());
        }
        let root = directory
            .canonicalize()
            .map_err(|error| error.to_string())?;
        let mut shards = BTreeMap::new();
        for filename in locations.values() {
            if shards.contains_key(filename) {
                continue;
            }
            if Path::new(filename).components().count() != 1
                || !matches!(
                    Path::new(filename).components().next(),
                    Some(std::path::Component::Normal(_))
                )
            {
                return Err("HF shard index must use local filenames".into());
            }
            let path = directory
                .join(filename)
                .canonicalize()
                .map_err(|error| error.to_string())?;
            if !path.starts_with(&root) {
                return Err("HF shard resolves outside model directory".into());
            }
            shards.insert(filename.clone(), Shard::open(path)?);
        }
        for (name, shard) in &locations {
            if !shards[shard].tensors.contains_key(name) {
                return Err(format!("HF shard lacks indexed weight {name}"));
            }
        }
        Ok(Self { shards, locations })
    }
    pub fn contains(&self, name: &str) -> bool {
        self.locations.contains_key(name)
    }
    pub fn tensor(&self, name: &str) -> Result<Tensor, String> {
        let shard = self
            .locations
            .get(name)
            .ok_or_else(|| format!("missing HF weight {name}"))?;
        self.shards[shard].tensor(name)
    }
    pub fn vector(&self, name: &str) -> Result<Vec<f32>, String> {
        let tensor = self.tensor(name)?;
        if tensor.shape.len() != 2 || tensor.shape[0] != 1 {
            return Err(format!("HF weight {name} is not a vector"));
        }
        tensor.to_f32()
    }
}
