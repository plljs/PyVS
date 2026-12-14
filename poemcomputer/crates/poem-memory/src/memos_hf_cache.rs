//! Portable CPU representation of real contiguous KV tensors, not text caches.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DType {
    F16,
    BF16,
    F32,
    F64,
}
impl DType {
    fn width(self) -> usize {
        match self {
            Self::F16 | Self::BF16 => 2,
            Self::F32 => 4,
            Self::F64 => 8,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tensor {
    pub dtype: DType,
    pub shape: Vec<usize>,
    /// Contiguous row-major little-endian scalar bytes, copied from a tensor.
    pub data: Vec<u8>,
}
impl Tensor {
    pub fn from_f32(shape: Vec<usize>, values: &[f32]) -> Result<Self, String> {
        let tensor = Self {
            dtype: DType::F32,
            shape,
            data: values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect(),
        };
        tensor.validate()?;
        Ok(tensor)
    }
    /// Restore the stored scalar payload on CPU for native model computation.
    pub fn to_f32(&self) -> Result<Vec<f32>, String> {
        self.validate()?;
        Ok(match self.dtype {
            DType::F32 => self
                .data
                .chunks_exact(4)
                .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
                .collect(),
            DType::F64 => self
                .data
                .chunks_exact(8)
                .map(|bytes| f64::from_le_bytes(bytes.try_into().unwrap()) as f32)
                .collect(),
            DType::BF16 => self
                .data
                .chunks_exact(2)
                .map(|bytes| {
                    f32::from_bits(u32::from(u16::from_le_bytes(bytes.try_into().unwrap())) << 16)
                })
                .collect(),
            DType::F16 => self
                .data
                .chunks_exact(2)
                .map(|bytes| {
                    let bits = u16::from_le_bytes(bytes.try_into().unwrap());
                    let sign = if bits & 0x8000 == 0 { 1.0f32 } else { -1.0f32 };
                    let exponent = (bits >> 10) & 31;
                    let fraction = bits & 1023;
                    match exponent {
                        0 => sign * (fraction as f32) * 2.0f32.powi(-24),
                        31 if fraction == 0 => sign * f32::INFINITY,
                        31 => f32::NAN,
                        _ => {
                            sign * (1.0 + fraction as f32 / 1024.0)
                                * 2.0f32.powi(exponent as i32 - 15)
                        }
                    }
                })
                .collect(),
        })
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.shape.len() < 2 || self.shape.iter().any(|dimension| *dimension == 0) {
            return Err("KV tensor requires nonzero dimensions and rank >= 2".into());
        }
        let size = self
            .shape
            .iter()
            .try_fold(self.dtype.width(), |size, dimension| {
                size.checked_mul(*dimension)
            })
            .ok_or("KV tensor byte size overflow")?;
        if size != self.data.len() {
            return Err("KV tensor shape/byte length mismatch".into());
        }
        Ok(())
    }
    /// torch.cat(..., dim=-2), including all outer batch/head dimensions.
    pub fn concat_sequence(tensors: &[&Self]) -> Result<Self, String> {
        let first = tensors.first().ok_or("KV concatenation needs tensors")?;
        first.validate()?;
        let axis = first.shape.len() - 2;
        let mut shape = first.shape.clone();
        shape[axis] = 0;
        for tensor in tensors {
            tensor.validate()?;
            if tensor.dtype != first.dtype
                || tensor.shape.len() != first.shape.len()
                || tensor
                    .shape
                    .iter()
                    .zip(&first.shape)
                    .enumerate()
                    .any(|(index, (a, b))| index != axis && a != b)
            {
                return Err("KV tensors have incompatible dtype or dimensions".into());
            }
            shape[axis] = shape[axis]
                .checked_add(tensor.shape[axis])
                .ok_or("KV sequence length overflow")?;
        }
        let total = tensors
            .iter()
            .try_fold(0usize, |sum, tensor| sum.checked_add(tensor.data.len()))
            .ok_or("KV concatenation byte size overflow")?;
        let mut data = Vec::new();
        data.try_reserve_exact(total)
            .map_err(|_| "KV concatenation allocation failed")?;
        let outer = first.shape[..axis].iter().product::<usize>();
        for row in 0..outer {
            for tensor in tensors {
                let stride = tensor.shape[axis] * tensor.shape[axis + 1] * tensor.dtype.width();
                data.extend_from_slice(&tensor.data[row * stride..(row + 1) * stride]);
            }
        }
        Ok(Self {
            dtype: first.dtype,
            shape,
            data,
        })
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub keys: Tensor,
    pub values: Tensor,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cache {
    pub version: u32,
    /// Immutable model revision/weight identity, not only a display name.
    pub model_identity: String,
    pub layers: Vec<Layer>,
}
impl Cache {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 || self.model_identity.is_empty() || self.layers.is_empty() {
            return Err("invalid KV cache version, model identity or layers".into());
        }
        for layer in &self.layers {
            layer.keys.validate()?;
            layer.values.validate()?;
            if layer.keys.dtype != layer.values.dtype || layer.keys.shape != layer.values.shape {
                return Err("KV layer key/value layout mismatch".into());
            }
        }
        Ok(())
    }
    pub fn concat(caches: &[&Self]) -> Result<Self, String> {
        let first = caches.first().ok_or("KV concatenation needs caches")?;
        first.validate()?;
        for cache in caches {
            cache.validate()?;
            if cache.model_identity != first.model_identity
                || cache.layers.len() != first.layers.len()
            {
                return Err("KV cache model identity or layer count mismatch".into());
            }
            for (left, right) in first.layers.iter().zip(&cache.layers) {
                if left.keys.dtype != right.keys.dtype
                    || left.keys.shape.len() != right.keys.shape.len()
                    || left
                        .keys
                        .shape
                        .iter()
                        .zip(&right.keys.shape)
                        .enumerate()
                        .any(|(axis, (a, b))| axis != left.keys.shape.len() - 2 && a != b)
                    || left.values.dtype != right.values.dtype
                    || left.values.shape.len() != right.values.shape.len()
                    || left
                        .values
                        .shape
                        .iter()
                        .zip(&right.values.shape)
                        .enumerate()
                        .any(|(axis, (a, b))| axis != left.values.shape.len() - 2 && a != b)
                {
                    return Err("KV caches have incompatible layer layouts".into());
                }
            }
        }
        let layers = (0..first.layers.len())
            .map(|index| {
                Ok(Layer {
                    keys: Tensor::concat_sequence(
                        &caches
                            .iter()
                            .map(|cache| &cache.layers[index].keys)
                            .collect::<Vec<_>>(),
                    )?,
                    values: Tensor::concat_sequence(
                        &caches
                            .iter()
                            .map(|cache| &cache.layers[index].values)
                            .collect::<Vec<_>>(),
                    )?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self {
            version: 1,
            model_identity: first.model_identity.clone(),
            layers,
        })
    }
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        serde_json::to_vec(self).map_err(|error| error.to_string())
    }
    pub fn from_bytes(bytes: &[u8], expected_model: &str) -> Result<Self, String> {
        let cache: Self = serde_json::from_slice(bytes).map_err(|error| error.to_string())?;
        cache.validate()?;
        if cache.model_identity != expected_model {
            return Err("KV cache belongs to another model".into());
        }
        Ok(cache)
    }
}
