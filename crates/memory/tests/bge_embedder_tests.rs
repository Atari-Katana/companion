//! Integration tests for `BgeSmallEmbedder` and `BgeWordPieceTokenizer`.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

use companion_memory::bge_embedder::BgeSmallEmbedder;
use companion_memory::bge_tokenizer::BgeWordPieceTokenizer;
use engram::EmbeddingProvider;

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

fn l2_norm(v: &[f32]) -> f32 {
    v.iter().map(|x| x * x).sum::<f32>().sqrt()
}

fn write_safetensors(path: &Path, tensors: &[(String, Vec<usize>, Vec<f32>)]) {
    let mut data = Vec::new();
    let mut meta = BTreeMap::new();
    for (name, shape, values) in tensors {
        let start = data.len();
        for &val in values {
            data.extend_from_slice(&val.to_le_bytes());
        }
        let end = data.len();
        meta.insert(
            name.clone(),
            serde_json::json!({
                "dtype": "F32",
                "shape": shape,
                "data_offsets": [start, end],
            }),
        );
    }
    let header_bytes = serde_json::to_vec(&meta).expect("serialize safetensors header");
    let header_len = (header_bytes.len() as u64).to_le_bytes();
    let mut out = Vec::with_capacity(8 + header_bytes.len() + data.len());
    out.extend_from_slice(&header_len);
    out.extend_from_slice(&header_bytes);
    out.extend_from_slice(&data);
    std::fs::write(path, out).expect("write safetensors file");
}

fn build_synthetic_model(dir: &Path, prefix: &str) {
    let vocab_size = 108_usize;
    let max_pos = 16_usize;
    let type_vocab = 2_usize;
    let h = 8_usize;
    let inter = 16_usize;
    let heads = 2_usize;

    let mut vocab = vec!["[PAD]".to_string(); 100];
    vocab.push("[UNK]".into());
    vocab.push("[CLS]".into());
    vocab.push("[SEP]".into());
    vocab.push("hello".into());
    vocab.push("world".into());
    vocab.push("rust".into());
    vocab.push("memory".into());
    vocab.push("!".into());
    assert_eq!(vocab.len(), vocab_size);
    std::fs::write(dir.join("vocab.txt"), vocab.join("\n")).expect("write vocab.txt");

    let cfg = serde_json::json!({
        "hidden_size": h,
        "num_hidden_layers": 1,
        "num_attention_heads": heads,
        "intermediate_size": inter,
        "max_position_embeddings": max_pos,
        "type_vocab_size": type_vocab,
        "vocab_size": vocab_size,
        "layer_norm_eps": 1e-12
    });
    std::fs::write(
        dir.join("config.json"),
        serde_json::to_string_pretty(&cfg).expect("serialize config"),
    )
    .expect("write config.json");

    let det_vec = |len: usize, seed: usize| -> Vec<f32> {
        (0..len)
            .map(|i| {
                let x = ((i + seed * 17) % 23) as f32 - 11.0;
                x * 0.03
            })
            .collect()
    };
    let ones = |len: usize| vec![1.0_f32; len];
    let zeros = |len: usize| vec![0.0_f32; len];
    let k = |name: &str| format!("{prefix}{name}");

    let tensors: Vec<(String, Vec<usize>, Vec<f32>)> = vec![
        (
            k("embeddings.word_embeddings.weight"),
            vec![vocab_size, h],
            det_vec(vocab_size * h, 1),
        ),
        (
            k("embeddings.position_embeddings.weight"),
            vec![max_pos, h],
            det_vec(max_pos * h, 2),
        ),
        (
            k("embeddings.token_type_embeddings.weight"),
            vec![type_vocab, h],
            det_vec(type_vocab * h, 3),
        ),
        (k("embeddings.LayerNorm.weight"), vec![h], ones(h)),
        (k("embeddings.LayerNorm.bias"), vec![h], zeros(h)),
        (
            k("encoder.layer.0.attention.self.query.weight"),
            vec![h, h],
            det_vec(h * h, 4),
        ),
        (
            k("encoder.layer.0.attention.self.query.bias"),
            vec![h],
            zeros(h),
        ),
        (
            k("encoder.layer.0.attention.self.key.weight"),
            vec![h, h],
            det_vec(h * h, 5),
        ),
        (
            k("encoder.layer.0.attention.self.key.bias"),
            vec![h],
            zeros(h),
        ),
        (
            k("encoder.layer.0.attention.self.value.weight"),
            vec![h, h],
            det_vec(h * h, 6),
        ),
        (
            k("encoder.layer.0.attention.self.value.bias"),
            vec![h],
            zeros(h),
        ),
        (
            k("encoder.layer.0.attention.output.dense.weight"),
            vec![h, h],
            det_vec(h * h, 7),
        ),
        (
            k("encoder.layer.0.attention.output.dense.bias"),
            vec![h],
            zeros(h),
        ),
        (
            k("encoder.layer.0.attention.output.LayerNorm.weight"),
            vec![h],
            ones(h),
        ),
        (
            k("encoder.layer.0.attention.output.LayerNorm.bias"),
            vec![h],
            zeros(h),
        ),
        (
            k("encoder.layer.0.intermediate.dense.weight"),
            vec![inter, h],
            det_vec(inter * h, 8),
        ),
        (
            k("encoder.layer.0.intermediate.dense.bias"),
            vec![inter],
            zeros(inter),
        ),
        (
            k("encoder.layer.0.output.dense.weight"),
            vec![h, inter],
            det_vec(h * inter, 9),
        ),
        (k("encoder.layer.0.output.dense.bias"), vec![h], zeros(h)),
        (
            k("encoder.layer.0.output.LayerNorm.weight"),
            vec![h],
            ones(h),
        ),
        (
            k("encoder.layer.0.output.LayerNorm.bias"),
            vec![h],
            zeros(h),
        ),
    ];

    write_safetensors(&dir.join("model.safetensors"), &tensors);
}

#[tokio::test]
async fn synthetic_mini_bert_loads_with_and_without_bert_prefix() {
    let dir_plain = tempfile::tempdir().expect("tempdir plain");
    build_synthetic_model(dir_plain.path(), "");

    let dir_prefixed = tempfile::tempdir().expect("tempdir prefixed");
    build_synthetic_model(dir_prefixed.path(), "bert.");

    let emb_plain = BgeSmallEmbedder::from_dir(dir_plain.path()).expect("load plain model");
    let emb_prefixed =
        BgeSmallEmbedder::from_dir(dir_prefixed.path()).expect("load bert-prefixed model");

    assert_eq!(emb_plain.dimensions(), 8);
    assert_eq!(emb_prefixed.dimensions(), 8);

    let v1 = emb_plain.embed_one("hello world!").expect("embed v1");
    let v2 = emb_plain.embed_one("hello world!").expect("embed v2");
    let v_pref = emb_prefixed
        .embed_one("hello world!")
        .expect("embed prefixed");
    let v_diff = emb_plain.embed_one("rust memory").expect("embed diff");

    assert_eq!(v1, v2);
    assert_eq!(v1, v_pref);
    assert_ne!(v1, v_diff);
    assert!((l2_norm(&v1) - 1.0).abs() < 1e-5);

    let batch = emb_plain
        .embed(&["hello world!", "rust memory"])
        .await
        .expect("async embed");
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0], v1);
    assert_eq!(batch[1], v_diff);

    let tok = BgeWordPieceTokenizer::from_vocab_file(&dir_plain.path().join("vocab.txt"))
        .expect("load vocab");
    assert_eq!(
        tok.encode("hello world!", 16),
        vec![101, 103, 104, 107, 102]
    );
}

#[tokio::test]
async fn cached_bge_small_produces_semantic_384d_embeddings() {
    let Some(embedder) = BgeSmallEmbedder::discover_cached() else {
        eprintln!("skipping cached BGE semantic test: model not found in HF cache");
        return;
    };

    assert_eq!(embedder.dimensions(), 384);

    let started = Instant::now();
    let vecs = embedder
        .embed(&["automobile", "car", "banana"])
        .await
        .expect("embed cached BGE");
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "BGE-small-en-v1.5 3-text batch inference took {:.2} ms",
        elapsed_ms
    );

    assert_eq!(vecs.len(), 3);
    for v in &vecs {
        assert_eq!(v.len(), 384);
        assert!(
            (l2_norm(v) - 1.0).abs() < 1e-4,
            "expected L2 norm ~1.0, got {}",
            l2_norm(v)
        );
    }

    let sim_car = cosine(&vecs[0], &vecs[1]);
    let sim_banana = cosine(&vecs[0], &vecs[2]);
    eprintln!(
        "cos(automobile, car) = {:.4}, cos(automobile, banana) = {:.4}",
        sim_car, sim_banana
    );
    assert!(
        sim_car > sim_banana,
        "expected cos(automobile, car) ({sim_car}) > cos(automobile, banana) ({sim_banana})"
    );
    assert!(
        sim_car > 0.70,
        "expected strong semantic similarity, got {sim_car}"
    );
}
