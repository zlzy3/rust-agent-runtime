use serde::Serialize;
use sha2::{Digest, Sha256};
use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum VectorError {
    #[error("向量维度不同：{left} 与 {right}")]
    DimensionMismatch { left: usize, right: usize },

    #[error("向量包含 NaN 或无穷")]
    NonFinite,

    #[error("零向量没有余弦方向")]
    ZeroVector,

    #[error("向量维度必须大于 0")]
    EmptyDimension,

    #[error("MMR lambda 必须在 0..=1")]
    InvalidLambda,
}

pub fn cosine_similarity(a: &[f32], b: &[f32]) -> Result<f32, VectorError> {
    if a.len() != b.len() {
        return Err(VectorError::DimensionMismatch {
            left: a.len(),
            right: b.len(),
        });
    }

    if a.is_empty() {
        return Err(VectorError::EmptyDimension);
    }

    if a.iter().chain(b).any(|value| !value.is_finite()) {
        return Err(VectorError::NonFinite);
    }

    let mut dot = 0.0_f64;
    let mut norm_a = 0.0_f64;
    let mut norm_b = 0.0_f64;

    // 同一次遍历累加点积与两个范数，f64 降低 f32 累加误差。
    for (&left, &right) in a.iter().zip(b) {
        let left = f64::from(left);
        let right = f64::from(right);
        dot += left * right;
        norm_a += left * left;
        norm_b += right * right;
    }

    if norm_a == 0.0 || norm_b == 0.0 {
        return Err(VectorError::ZeroVector);
    }

    Ok((dot / (norm_a.sqrt() * norm_b.sqrt())) as f32)
}

pub fn embed(text: &str, dimensions: usize) -> Result<Vec<f32>, VectorError> {
    if dimensions == 0 {
        return Err(VectorError::EmptyDimension);
    }

    let mut vector = vec![0.0; dimensions];

    for token in text
        .split(|character: char| !character.is_alphanumeric())
        .filter(|token| !token.is_empty())
    {
        let token = token.to_lowercase();
        let digest = Sha256::digest(token.as_bytes());
        let index = u64::from_le_bytes(digest[..8].try_into().unwrap()) as usize % dimensions;
        // 符号只由桶下标决定，因此同一桶的 token 不会互相抵消成零向量。
        let sign = if index & 1 == 0 { 1.0 } else { -1.0 };
        vector[index] += sign;
    }

    Ok(vector)
}

#[derive(Clone, Debug, Serialize)]
pub struct Document {
    pub id: String,
    pub text: String,
    #[serde(skip)]
    pub embedding: Vec<f32>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SearchHit {
    pub document: Document,
    pub score: f32,
}

impl Document {
    pub fn new(id: &str, text: &str, embedding: Vec<f32>) -> Self {
        Self {
            id: id.to_owned(),
            text: text.to_owned(),
            embedding,
        }
    }
}

pub struct SearchEngine {
    dimensions: usize,
    documents: Vec<Document>,
}

impl SearchEngine {
    pub fn from_documents(
        dimensions: usize,
        documents: Vec<Document>,
    ) -> Result<Self, VectorError> {
        if dimensions == 0 {
            return Err(VectorError::EmptyDimension);
        }

        let mut documents = documents;
        documents.sort_by(|left, right| left.id.cmp(&right.id));

        for document in &documents {
            if document.embedding.len() != dimensions {
                return Err(VectorError::DimensionMismatch {
                    left: dimensions,
                    right: document.embedding.len(),
                });
            }

            cosine_similarity(&document.embedding, &document.embedding)?;
        }

        Ok(Self {
            dimensions,
            documents,
        })
    }

    pub fn from_texts(dimensions: usize, texts: &[(&str, &str)]) -> Result<Self, VectorError> {
        let mut documents = Vec::new();

        for &(id, text) in texts {
            documents.push(Document::new(id, text, embed(text, dimensions)?));
        }

        Self::from_documents(dimensions, documents)
    }
}

#[derive(Debug)]
struct HeapItem {
    score: f32,
    index: usize,
}

impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.score.to_bits() == other.score.to_bits() && self.index == other.index
    }
}

impl Eq for HeapItem {}

impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> Ordering {
        self.score
            .total_cmp(&other.score)
            .then_with(|| other.index.cmp(&self.index))
    }
}

impl SearchEngine {
    pub fn top_k(&self, query: &[f32], k: usize) -> Result<Vec<SearchHit>, VectorError> {
        if k == 0 {
            return Ok(Vec::new());
        }

        if query.len() != self.dimensions {
            return Err(VectorError::DimensionMismatch {
                left: self.dimensions,
                right: query.len(),
            });
        }
        // 即使文档集合为空，也要验证查询自身的维度、有限值和零范数。
        cosine_similarity(query, query)?;

        let mut heap: BinaryHeap<Reverse<HeapItem>> = BinaryHeap::new();

        for (index, document) in self.documents.iter().enumerate() {
            let score = cosine_similarity(query, &document.embedding)?;
            let item = HeapItem { score, index };

            if heap.len() < k {
                heap.push(Reverse(item));
            } else {
                let should_replace = heap
                    .peek()
                    .map(|Reverse(worst)| item.cmp(worst) == Ordering::Greater)
                    .unwrap_or(false);

                if should_replace {
                    // Reverse 让堆顶成为当前 k 项中的最差项，新项更好就替换它。
                    heap.pop();
                    heap.push(Reverse(item));
                }
            }
        }

        let mut hits: Vec<SearchHit> = heap
            .into_iter()
            .map(|Reverse(item)| SearchHit {
                document: self.documents[item.index].clone(),
                score: item.score,
            })
            .collect();

        hits.sort_by(|left, right| {
            right
                .score
                .total_cmp(&left.score)
                .then_with(|| left.document.id.cmp(&right.document.id))
        });
        Ok(hits)
    }

    fn mmr(
        &self,
        candidates: Vec<SearchHit>,
        k: usize,
        lambda: f32,
    ) -> Result<Vec<SearchHit>, VectorError> {
        if !(0.0..=1.0).contains(&lambda) || !lambda.is_finite() {
            return Err(VectorError::InvalidLambda);
        }

        if candidates.is_empty() || k == 0 {
            return Ok(Vec::new());
        }

        let mut remaining = candidates;
        let mut selected: Vec<SearchHit> = vec![remaining.remove(0)];

        while selected.len() < k && !remaining.is_empty() {
            let mut best: Option<(SearchHit, f32)> = None;

            for hit in &remaining {
                let mut max_redundancy = f32::NEG_INFINITY;

                for chosen in &selected {
                    let similarity =
                        cosine_similarity(&hit.document.embedding, &chosen.document.embedding)?;
                    max_redundancy = max_redundancy.max(similarity);
                }

                // 相关性越高越好，与已选文档越相似则惩罚越大。
                let value = lambda * hit.score - (1.0 - lambda) * max_redundancy;
                let replace = match &best {
                    None => true,
                    Some((current, best_value)) => match value.total_cmp(best_value) {
                        Ordering::Greater => true,
                        Ordering::Equal => hit.document.id < current.document.id,
                        Ordering::Less => false,
                    },
                };

                if replace {
                    best = Some((hit.clone(), value));
                }
            }

            if let Some((best_hit, _)) = best {
                remaining.retain(|hit| hit.document.id != best_hit.document.id);
                selected.push(best_hit);
            }
        }

        Ok(selected)
    }

    pub fn search(
        &self,
        query: &str,
        k: usize,
        mmr_lambda: Option<f32>,
    ) -> Result<Vec<SearchHit>, VectorError> {
        if k == 0 {
            return Ok(Vec::new());
        }

        let query_vector = embed(query, self.dimensions)?;
        let candidate_count = mmr_lambda.map_or(k, |_| k.saturating_mul(4).max(k));
        let candidates = self.top_k(&query_vector, candidate_count)?;

        match mmr_lambda {
            Some(lambda) => self.mmr(candidates, k, lambda),
            None => Ok(candidates),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cosine_rejects_dimension_zero_and_nan() {
        assert!(matches!(
            cosine_similarity(&[1.0], &[1.0, 0.0]),
            Err(VectorError::DimensionMismatch { .. })
        ));
        assert!(matches!(
            cosine_similarity(&[0.0, 0.0], &[1.0, 0.0]),
            Err(VectorError::ZeroVector)
        ));
        assert!(matches!(
            cosine_similarity(&[f32::NAN, 0.0], &[1.0, 0.0]),
            Err(VectorError::NonFinite)
        ));
    }

    #[test]
    fn min_heap_returns_stable_top_two() {
        let engine = SearchEngine::from_documents(
            2,
            vec![
                Document::new("c", "c", vec![0.0, 1.0]),
                Document::new("b", "b", vec![0.8, 0.2]),
                Document::new("a", "a", vec![1.0, 0.0]),
            ],
        )
        .unwrap();

        let hits = engine.top_k(&[1.0, 0.0], 2).unwrap();
        let ids: Vec<&str> = hits.iter().map(|hit| hit.document.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "b"]);
    }

    #[test]
    fn mmr_can_choose_diverse_document() {
        let engine = SearchEngine::from_documents(
            2,
            vec![
                Document::new("a", "a", vec![1.0, 0.0]),
                Document::new("b", "b", vec![0.8, 0.2]),
                Document::new("c", "c", vec![0.0, 1.0]),
            ],
        )
        .unwrap();

        let candidates = engine.top_k(&[1.0, 0.0], 3).unwrap();
        let hits = engine.mmr(candidates, 2, 0.2).unwrap();
        let ids: Vec<&str> = hits.iter().map(|hit| hit.document.id.as_str()).collect();
        assert_eq!(ids, vec!["a", "c"]);
    }
}
