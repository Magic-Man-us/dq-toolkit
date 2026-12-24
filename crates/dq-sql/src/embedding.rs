//! Static Model2Vec inference. Search can only open a local model. The embedding
//! command may populate the Hub cache on first use.
use crate::vectors::{model_id, DIM};
use half::f16;
use kitoken::{Definition, Kitoken, SpecialTokenKind};
use safetensors::{Dtype, SafeTensors};
use serde::Deserialize;
use std::{fs, path::Path};

type LoadError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Deserialize)]
struct Config {
    normalize: Option<bool>,
    #[serde(default = "default_max_length")]
    max_length: Option<usize>,
}

fn default_max_length() -> Option<usize> {
    Some(512)
}

fn existing(path: std::path::PathBuf) -> Result<std::path::PathBuf, LoadError> {
    if path.is_file() {
        Ok(path)
    } else {
        Err("missing model file".into())
    }
}

fn median_token_chars(raw: &[u8]) -> Result<usize, LoadError> {
    let data: serde_json::Value = serde_json::from_slice(raw)?;
    let mut words = std::collections::HashSet::new();
    match &data["model"]["vocab"] {
        serde_json::Value::Object(vocab) => words.extend(vocab.keys().map(String::as_str)),
        serde_json::Value::Array(vocab) => {
            words.extend(vocab.iter().filter_map(|row| row[0].as_str()))
        }
        _ => return Ok(1),
    }
    if let Some(added) = data["added_tokens"].as_array() {
        words.extend(added.iter().filter_map(|t| t["content"].as_str()));
    }
    let mut lens: Vec<_> = words.iter().map(|w| w.chars().count()).collect();
    if lens.is_empty() {
        return Ok(1);
    }
    lens.sort_unstable();
    Ok((lens[(lens.len() - 1) / 2] + lens[lens.len() / 2]) / 2)
}

struct Table {
    bytes: Vec<u8>,
    offset: usize,
    dtype: Dtype,
    mapping: Vec<usize>,
    weights: Vec<f32>,
}

impl Table {
    fn load(bytes: Vec<u8>, tokens: usize) -> Result<Self, LoadError> {
        let tensors = SafeTensors::deserialize(&bytes)?;
        let matrix = ["embeddings", "embedding.weight", "0"]
            .into_iter()
            .find_map(|key| tensors.tensor(key).ok())
            .ok_or("missing embedding table")?;
        let [rows, DIM] = *matrix.shape() else {
            return Err(format!("expected an embedding table with {DIM} columns").into());
        };
        let dtype = matrix.dtype();
        if rows == 0 || !matches!(dtype, Dtype::F32 | Dtype::F16 | Dtype::I8) {
            return Err("expected a nonempty F32, F16 or I8 embedding table".into());
        }
        // Retain the original packed table. Only decode selected rows at query time.
        let offset = matrix.data().as_ptr() as usize - bytes.as_ptr() as usize;
        let mut mapping = Vec::new();
        let mut weights = Vec::new();
        if let Ok(t) = tensors.tensor("mapping") {
            let data = t.data();
            mapping = match t.dtype() {
                Dtype::I32 => data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&b| usize::try_from(i32::from_le_bytes(b)))
                    .collect::<Result<_, _>>()?,
                Dtype::I64 => data
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|&b| usize::try_from(i64::from_le_bytes(b)))
                    .collect::<Result<_, _>>()?,
                _ => return Err("invalid mapping dtype".into()),
            };
        }
        if mapping.iter().any(|&row| row >= rows) || (mapping.len() < tokens && rows < tokens) {
            return Err("embedding table does not cover tokenizer vocabulary".into());
        }
        if let Ok(t) = tensors.tensor("weights") {
            let data = t.data();
            weights = match t.dtype() {
                Dtype::F16 => data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&b| f16::from_le_bytes(b).to_f32())
                    .collect(),
                Dtype::F32 => data
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|&b| f32::from_le_bytes(b))
                    .collect(),
                Dtype::F64 => data
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|&b| f64::from_le_bytes(b) as f32)
                    .collect(),
                _ => return Err("invalid weight dtype".into()),
            };
            if weights.iter().any(|w| !w.is_finite()) {
                return Err("non-finite token weight".into());
            }
        }
        let end = offset + matrix.data().len();
        let mut bytes = bytes;
        bytes.truncate(end);
        Ok(Self {
            bytes,
            offset,
            dtype,
            mapping,
            weights,
        })
    }

    fn accumulate(&self, token: usize, sum: &mut [f32]) -> Result<(), String> {
        let index = self.mapping.get(token).copied().unwrap_or(token);
        let weight = self.weights.get(token).copied().unwrap_or(1.);
        let row = self.bytes[self.offset..]
            .chunks_exact(DIM * self.dtype.bitsize() / 8)
            .nth(index)
            .ok_or("token outside model vocabulary")?;
        match self.dtype {
            Dtype::I8 => {
                for (v, &b) in sum.iter_mut().zip(row) {
                    *v += f32::from(b as i8) * weight;
                }
            }
            Dtype::F16 => {
                for (v, &b) in sum.iter_mut().zip(row.as_chunks::<2>().0) {
                    *v += f16::from_le_bytes(b).to_f32() * weight;
                }
            }
            Dtype::F32 => {
                for (v, &b) in sum.iter_mut().zip(row.as_chunks::<4>().0) {
                    *v += f32::from_le_bytes(b) * weight;
                }
            }
            _ => unreachable!("validated embedding dtype"),
        }
        Ok(())
    }
}

pub struct Embedder {
    id: String,
    fingerprint: String,
    tokenizer: Kitoken,
    unknown: Option<u32>,
    normalize: bool,
    table: Table,
    max_length: usize,
    raw_tokenizer: Vec<u8>,
    max_chars: std::sync::OnceLock<usize>,
}

impl Embedder {
    pub fn load() -> Result<Self, String> {
        Self::open(model_id(), true).map_err(|err| err.to_string())
    }

    pub fn cached() -> Result<Self, String> {
        Self::open(model_id(), false).map_err(|err| err.to_string())
    }

    fn open(id: String, download: bool) -> Result<Self, LoadError> {
        let cache = hf_hub::Cache::from_env().model(id.clone());
        let file = |name: &str| -> Result<_, LoadError> {
            if Path::new(&id).is_dir() {
                return Ok(Path::new(&id).join(name));
            }
            if let Some(path) = cache.get(name) {
                return Ok(path);
            }
            if !download {
                return Err(format!("uncached {id}/{name}, run dq-sql embed").into());
            }
            let api = hf_hub::api::sync::ApiBuilder::from_env()
                .with_progress(false)
                .build()?;
            Ok(api.model(id.clone()).get(name)?)
        };
        // Support both the root Model2Vec files and Sentence Transformers layouts.
        let config = file("config.json")
            .and_then(existing)
            .or_else(|_| file("config_sentence_transformers.json").and_then(existing))
            .or_else(|err| {
                if !Path::new(&id).is_dir() {
                    return Err(err);
                }
                existing(Path::new(&id).join("../config_sentence_transformers.json"))
            })?;
        let config: Config = serde_json::from_slice(&fs::read(config)?)?;
        let (tokenizer_path, weights) = match file("tokenizer.json").and_then(existing) {
            Ok(path) => (path, file("model.safetensors")?),
            Err(_) => (
                file("0_StaticEmbedding/tokenizer.json")?,
                file("0_StaticEmbedding/model.safetensors")?,
            ),
        };
        let raw_tokenizer = fs::read(tokenizer_path)?;
        let mut definition = Definition::from_tokenizers_slice(&raw_tokenizer)?;
        let max_length = config.max_length.unwrap_or(usize::MAX);
        definition.config.processing.clear();
        let unknown = definition
            .specials
            .iter()
            .find(|t| t.kind == SpecialTokenKind::Unknown)
            .map(|t| t.id);
        let tokens = definition
            .model
            .vocab()
            .iter()
            .map(|t| t.id)
            .chain(definition.specials.iter().map(|t| t.id))
            .max()
            .ok_or("empty tokenizer")? as usize
            + 1;
        let tokenizer = Kitoken::from_definition(definition)?;
        let weights = fs::read(weights)?;
        // Identify the loaded snapshot even when a local model changes in place.
        let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
        digest.update(b"dq-model2vec-v1");
        digest.update(&(max_length as u64).to_le_bytes());
        digest.update(&[config.normalize.unwrap_or(true) as u8]);
        digest.update(&(raw_tokenizer.len() as u64).to_le_bytes());
        digest.update(&raw_tokenizer);
        digest.update(&weights);
        let table = Table::load(weights, tokens)?;
        let fingerprint = format!("{:?}", digest.finish());
        Ok(Self {
            fingerprint,
            id,
            tokenizer,
            unknown,
            normalize: config.normalize.unwrap_or(true),
            table,
            max_length,
            raw_tokenizer,
            max_chars: std::sync::OnceLock::new(),
        })
    }

    pub(crate) fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn encode_query(&self, text: &str) -> Result<Vec<f32>, String> {
        // Only long inputs need the original vocabulary median. Measure before
        // WordPiece prefixes are stripped and reuse the result throughout a rebuild.
        let text = if text.len() > self.max_length {
            let max_chars = if let Some(limit) = self.max_chars.get() {
                *limit
            } else {
                let limit = self.max_length.saturating_mul(
                    median_token_chars(&self.raw_tokenizer).map_err(|e| e.to_string())?,
                );
                *self.max_chars.get_or_init(|| limit)
            };
            text.char_indices()
                .nth(max_chars)
                .map_or(text, |(end, _)| &text[..end])
        } else {
            text
        };
        let ids = self
            .tokenizer
            .encode(text, true)
            .map_err(|e| e.to_string())?;
        let mut sum = vec![0.0f32; DIM];
        let mut count = 0;
        for id in ids
            .into_iter()
            .take(self.max_length)
            .filter(|id| Some(*id) != self.unknown)
        {
            self.table.accumulate(id as usize, &mut sum)?;
            count += 1;
        }
        // Keep the same accumulation order as the original Model2Vec cache.
        let mut lanes = [0.0f32; 16];
        for (i, v) in sum.iter_mut().enumerate() {
            *v /= count.max(1) as f32;
            lanes[i % 16] += *v * *v;
        }
        if self.normalize {
            let norm = lanes.iter().sum::<f32>().sqrt().max(1e-12);
            for v in &mut sum {
                *v /= norm;
            }
        }
        Ok(sum)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use safetensors::tensor::{serialize, TensorView};

    #[test]
    fn median_counts_original_prefixes_and_unicode() {
        let tokenizer = r###"{"model":{"vocab":{"é":0,"word":1,"##abcd":2}},"added_tokens":[{"content":"word"},{"content":"[UNKNOWN]"}]}"###;
        assert_eq!(median_token_chars(tokenizer.as_bytes()).unwrap(), 5);
    }

    #[test]
    fn signed_quantized_rows_use_token_weights_before_pooling() {
        let bytes = [vec![2u8; DIM], vec![(-3i8) as u8; DIM]].concat();
        let weights = [0.5f32, 0.25, 2.0].map(f32::to_le_bytes).concat();
        let mapping = [1i32, 0, 1].map(i32::to_le_bytes).concat();
        let packed = serialize(
            [
                (
                    "embeddings",
                    TensorView::new(Dtype::I8, vec![2, DIM], &bytes).unwrap(),
                ),
                (
                    "weights",
                    TensorView::new(Dtype::F32, vec![3], &weights).unwrap(),
                ),
                (
                    "mapping",
                    TensorView::new(Dtype::I32, vec![3], &mapping).unwrap(),
                ),
            ],
            None,
        )
        .unwrap();
        let table = Table::load(packed, 3).unwrap();
        let mut sum = [0.0; DIM];
        for token in 0..3 {
            table.accumulate(token, &mut sum).unwrap();
        }
        assert_eq!(sum, [-7.; DIM]);
    }

    #[test]
    fn half_precision_supports_aliases_and_rejects_bad_mappings() {
        let bytes = f16::from_f32(-0.25).to_le_bytes().repeat(DIM);
        let weights = 2f64.to_le_bytes();
        for row in [0i64, 1, -1] {
            let mapping = row.to_le_bytes();
            let packed = serialize(
                [
                    (
                        "embedding.weight",
                        TensorView::new(Dtype::F16, vec![1, DIM], &bytes).unwrap(),
                    ),
                    (
                        "weights",
                        TensorView::new(Dtype::F64, vec![1], &weights).unwrap(),
                    ),
                    (
                        "mapping",
                        TensorView::new(Dtype::I64, vec![1], &mapping).unwrap(),
                    ),
                ],
                None,
            )
            .unwrap();
            let result = Table::load(packed, 1);
            if row != 0 {
                assert!(result.is_err());
                continue;
            }
            let mut sum = [0.; DIM];
            result.unwrap().accumulate(0, &mut sum).unwrap();
            assert_eq!(sum, [-0.5; DIM]);
        }
    }
}
