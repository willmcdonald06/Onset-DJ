// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reading the model's weights from a safetensors file: an 8-byte little-endian header
//! length, a JSON header naming each tensor's type, shape and place, then the data.

use std::collections::HashMap;
use std::path::Path;

use crate::Error;

/// Largest header taken seriously. The HTDemucs one is about 60 kB.
const MAX_HEADER: usize = 16 << 20;

pub struct Weights {
    data: Vec<u8>,
    tensors: HashMap<String, Tensor>,
}

struct Tensor {
    half: bool,
    shape: Vec<usize>,
    start: usize,
    end: usize,
}

impl Weights {
    pub fn read(path: &Path) -> Result<Self, Error> {
        Self::parse(std::fs::read(path)?)
    }

    pub fn parse(mut file: Vec<u8>) -> Result<Self, Error> {
        let length = file
            .first_chunk::<8>()
            .map(|b| u64::from_le_bytes(*b))
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| *n <= MAX_HEADER)
            .ok_or_else(|| Error::Model("not a safetensors file".into()))?;
        let header = file
            .get(8..8 + length)
            .ok_or_else(|| Error::Model("the file is cut short".into()))?;
        let header: serde_json::Map<String, serde_json::Value> =
            serde_json::from_slice(header).map_err(|e| Error::Model(e.to_string()))?;
        let data = file.split_off(8 + length);
        let mut tensors = HashMap::new();
        for (name, info) in header {
            if name == "__metadata__" {
                continue;
            }
            let tensor = Self::tensor(&info)
                .filter(|t| t.end <= data.len())
                .ok_or_else(|| Error::Model(format!("bad tensor {name}")))?;
            tensors.insert(name, tensor);
        }
        Ok(Self { data, tensors })
    }

    fn tensor(info: &serde_json::Value) -> Option<Tensor> {
        let half = match info.get("dtype")?.as_str()? {
            "F16" => true,
            "F32" => false,
            _ => return None,
        };
        let shape = info
            .get("shape")?
            .as_array()?
            .iter()
            .map(|n| n.as_u64().map(|n| n as usize))
            .collect::<Option<Vec<_>>>()?;
        let offsets = info.get("data_offsets")?.as_array()?;
        let start = offsets.first()?.as_u64()? as usize;
        let end = offsets.get(1)?.as_u64()? as usize;
        let size = match half {
            true => 2,
            false => 4,
        };
        let count = shape
            .iter()
            .try_fold(size, |n: usize, d| n.checked_mul(*d))?;
        (end.checked_sub(start)? == count).then_some(Tensor {
            half,
            shape,
            start,
            end,
        })
    }

    /// A tensor's values, checked to have `shape`. Trailing dimensions of 1 don't
    /// count (the 2D convolutions' kernels are `[8, 1]`).
    pub fn get(&self, name: &str, shape: &[usize]) -> Result<Vec<f32>, Error> {
        let tensor = self
            .tensors
            .get(name)
            .ok_or_else(|| Error::Model(format!("{name} is missing")))?;
        if trimmed(&tensor.shape) != trimmed(shape) {
            return Err(Error::Model(format!(
                "{name} has shape {:?}, expected {shape:?}",
                tensor.shape
            )));
        }
        let bytes = &self.data[tensor.start..tensor.end];
        Ok(match tensor.half {
            true => bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|b| half_to_f32(u16::from_le_bytes(*b)))
                .collect(),
            false => bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b))
                .collect(),
        })
    }
}

fn trimmed(shape: &[usize]) -> &[usize] {
    let keep = shape.iter().rposition(|d| *d != 1).map_or(0, |i| i + 1);
    &shape[..keep]
}

fn half_to_f32(bits: u16) -> f32 {
    let sign = match bits & 0x8000 {
        0 => 1.0,
        _ => -1.0,
    };
    let exponent = i32::from(bits >> 10 & 0x1f);
    let fraction = f32::from(bits & 0x3ff);
    match exponent {
        0 => sign * fraction * 2f32.powi(-24),
        31 if fraction == 0.0 => sign * f32::INFINITY,
        31 => f32::NAN,
        _ => sign * (1.0 + fraction / 1024.0) * 2f32.powi(exponent - 15),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats() {
        assert_eq!(half_to_f32(0x3c00), 1.0);
        assert_eq!(half_to_f32(0xc000), -2.0);
        assert_eq!(half_to_f32(0x3555), 0.333_251_95);
        assert_eq!(half_to_f32(0x0001), 5.960_464_5e-8);
        assert_eq!(half_to_f32(0x7bff), 65504.0);
    }

    fn file(header: &str, data: &[u8]) -> Vec<u8> {
        let mut out = (header.len() as u64).to_le_bytes().to_vec();
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn reads_tensors_and_checks_shapes() {
        let header = r#"{"__metadata__":{"k":"v"},
            "a":{"dtype":"F32","shape":[2,1],"data_offsets":[0,8]}}"#;
        let data: Vec<u8> = [1.5f32, -2.0]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let weights = Weights::parse(file(header, &data)).unwrap();
        assert_eq!(weights.get("a", &[2]).unwrap(), [1.5, -2.0]);
        assert!(weights.get("a", &[3]).is_err());
        assert!(weights.get("b", &[2]).is_err());
    }

    #[test]
    fn broken_files_are_errors() {
        assert!(Weights::parse(b"abc".to_vec()).is_err());
        assert!(Weights::parse(u64::MAX.to_le_bytes().to_vec()).is_err());
        assert!(Weights::parse(file("{}", &[])).is_ok());
        let past_end = r#"{"a":{"dtype":"F32","shape":[2],"data_offsets":[0,8]}}"#;
        assert!(Weights::parse(file(past_end, &[0; 4])).is_err());
        let backwards = r#"{"a":{"dtype":"F32","shape":[2],"data_offsets":[8,0]}}"#;
        assert!(Weights::parse(file(backwards, &[0; 8])).is_err());
    }
}
