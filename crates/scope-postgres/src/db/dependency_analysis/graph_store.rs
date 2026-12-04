use super::{DependencyAnalysisClaim, dependency_version};
use crate::error::PostgresError;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use scope_domain::{
    dependency_analysis::{StoredDependencyAnalysis, view_manifest_hash},
    dependency_graph::DependencyGraph,
    repo_config::RepoConfig,
};
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement};
use std::io::{Read, Write};

pub(super) const GRAPH_CODEC_VERSION: i16 = 1;
const GRAPH_MAGIC: &[u8; 4] = b"SCG1";
const MAX_DECOMPRESSED_GRAPH_BYTES: u64 = 32 * 1024 * 1024;

pub(super) fn encode_graph_bytes(graph: &DependencyGraph) -> Result<Vec<u8>, PostgresError> {
    let raw = graph.to_bytes().map_err(PostgresError::internal)?;
    if raw.len() as u64 > MAX_DECOMPRESSED_GRAPH_BYTES {
        return Err(oversized_graph());
    }
    let mut encoder = GzEncoder::new(GRAPH_MAGIC.to_vec(), Compression::default());
    encoder.write_all(&raw).map_err(PostgresError::internal)?;
    encoder.finish().map_err(PostgresError::internal)
}

pub(super) fn decode_graph_bytes(bytes: &[u8]) -> Result<DependencyGraph, PostgresError> {
    let compressed = bytes.strip_prefix(GRAPH_MAGIC.as_slice()).ok_or_else(|| {
        PostgresError::internal_message("dependency graph bytes have an unknown header")
    })?;
    let mut raw = Vec::new();
    GzDecoder::new(compressed)
        .take(MAX_DECOMPRESSED_GRAPH_BYTES + 1)
        .read_to_end(&mut raw)
        .map_err(PostgresError::internal)?;
    if raw.len() as u64 > MAX_DECOMPRESSED_GRAPH_BYTES {
        return Err(oversized_graph());
    }
    DependencyGraph::from_bytes(&raw).map_err(PostgresError::internal)
}

pub(super) enum DependencyGraphUpdate {
    Replace(Box<DependencyGraph>),
    KeepCurrentHead,
}

pub(super) struct EncodedDependencyGraph {
    keep_current_head: bool,
    extractor_versions_key: String,
    bytes: Vec<u8>,
    graph: DependencyGraph,
}

impl EncodedDependencyGraph {
    pub(super) fn encode(
        analysis: &StoredDependencyAnalysis,
        update: DependencyGraphUpdate,
    ) -> Result<Self, PostgresError> {
        let (graph, keep_current_head) = match update {
            DependencyGraphUpdate::Replace(graph) => (*graph, false),
            DependencyGraphUpdate::KeepCurrentHead => {
                (DependencyGraph::from_analysis(analysis), true)
            }
        };
        if graph.commit_oid != analysis.commit_oid {
            return Err(PostgresError::internal_message(
                "dependency graph commit does not match its analysis",
            ));
        }
        graph.validate().map_err(PostgresError::internal)?;
        Ok(Self {
            keep_current_head,
            extractor_versions_key: graph.extractor_versions.canonical_key(),
            bytes: encode_graph_bytes(&graph)?,
            graph,
        })
    }
}

pub(super) async fn store_dependency_graph<C: ConnectionTrait>(
    conn: &C,
    claim: &DependencyAnalysisClaim,
    config: &RepoConfig,
    graph: EncodedDependencyGraph,
    now: i64,
) -> Result<DependencyGraph, PostgresError> {
    let view_id = config.views().full();
    let manifest_hash = view_manifest_hash(view_id, &[("head", &claim.git_head.head_oid)]);
    let kept = if graph.keep_current_head {
        refresh_current_head_graph(conn, claim, view_id.as_str(), &manifest_hash, now).await?
    } else {
        None
    };
    let extractor_key = kept.as_ref().map_or_else(
        || graph.extractor_versions_key.clone(),
        |(key, _)| key.clone(),
    );
    conn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "DELETE FROM scope_dependency_graphs
         WHERE repo_id = $1 AND view_id = $2
           AND (view_manifest_hash, extractor_versions_key) <> ($3, $4)",
        [
            claim.incarnation.repository_id().into(),
            view_id.as_str().into(),
            manifest_hash.clone().into(),
            extractor_key.clone().into(),
        ],
    ))
    .await?;
    if let Some((_, bytes)) = kept {
        return decode_graph_bytes(&bytes);
    }
    conn.execute_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        r#"
            INSERT INTO scope_dependency_graphs (
                repo_id, view_id, view_manifest_hash, extractor_versions_key, incarnation_id,
                repo_version, head_oid, codec_version, graph_bytes, updated_at_unix
            ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
            ON CONFLICT (repo_id, view_id, view_manifest_hash, extractor_versions_key)
            DO UPDATE SET
                incarnation_id = EXCLUDED.incarnation_id, repo_version = EXCLUDED.repo_version,
                head_oid = EXCLUDED.head_oid, codec_version = EXCLUDED.codec_version,
                graph_bytes = EXCLUDED.graph_bytes, updated_at_unix = EXCLUDED.updated_at_unix
        "#,
        [
            claim.incarnation.repository_id().into(),
            view_id.as_str().into(),
            manifest_hash.into(),
            extractor_key.into(),
            claim.incarnation.incarnation_id().into(),
            dependency_version(claim.content_version)?.into(),
            claim.git_head.head_oid.clone().into(),
            GRAPH_CODEC_VERSION.into(),
            graph.bytes.into(),
            now.into(),
        ],
    ))
    .await?;
    Ok(graph.graph)
}

async fn refresh_current_head_graph<C: ConnectionTrait>(
    conn: &C,
    claim: &DependencyAnalysisClaim,
    view_id: &str,
    manifest_hash: &str,
    now: i64,
) -> Result<Option<(String, Vec<u8>)>, PostgresError> {
    conn.query_one_raw(Statement::from_sql_and_values(
        DatabaseBackend::Postgres,
        "UPDATE scope_dependency_graphs
         SET repo_version = $5, updated_at_unix = $6
         WHERE (repo_id, view_id, view_manifest_hash, extractor_versions_key) = (
             SELECT repo_id, view_id, view_manifest_hash, extractor_versions_key
             FROM scope_dependency_graphs
             WHERE repo_id = $1 AND view_id = $2 AND view_manifest_hash = $3
               AND incarnation_id = $4 AND head_oid = $7 AND codec_version = $8
             ORDER BY updated_at_unix DESC LIMIT 1
         )
         RETURNING extractor_versions_key, graph_bytes",
        [
            claim.incarnation.repository_id().into(),
            view_id.into(),
            manifest_hash.into(),
            claim.incarnation.incarnation_id().into(),
            dependency_version(claim.content_version)?.into(),
            now.into(),
            claim.git_head.head_oid.clone().into(),
            GRAPH_CODEC_VERSION.into(),
        ],
    ))
    .await?
    .map(|row| {
        Ok((
            super::database_value::<String>(&row, "extractor_versions_key")?,
            super::database_value::<Vec<u8>>(&row, "graph_bytes")?,
        ))
    })
    .transpose()
}

fn oversized_graph() -> PostgresError {
    PostgresError::resource_exhausted(format!(
        "dependency graph exceeds {MAX_DECOMPRESSED_GRAPH_BYTES} bytes"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use scope_domain::{
        dependency_analysis::{DependencyEdge, DependencyEdgeKind},
        dependency_graph::{DependencyRoot, DependencyRootKind},
    };

    fn graph() -> DependencyGraph {
        DependencyGraph::from_analysis(&StoredDependencyAnalysis {
            commit_oid: "a".repeat(40),
            analyzer_version: "analyzer".into(),
            analyzed_files: vec!["a.ts".into(), "b.ts".into()],
            unsupported_files: vec!["c.css".into()],
            edges: vec![DependencyEdge {
                source_path: "a.ts".into(),
                target_path: "b.ts".into(),
                kind: DependencyEdgeKind::Import,
            }],
            gaps: Vec::new(),
            discovered_roots: vec![DependencyRoot::new(
                "a.ts",
                DependencyRootKind::PackageEntry,
                "package.json#main",
            )],
        })
    }

    fn framed(raw: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(GRAPH_MAGIC.to_vec(), Compression::fast());
        encoder.write_all(raw).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn graphs_round_trip_through_the_compressed_codec() {
        let graph = graph();
        let bytes = encode_graph_bytes(&graph).unwrap();
        assert!(bytes.starts_with(GRAPH_MAGIC));
        assert!(bytes.len() > GRAPH_MAGIC.len());
        let decoded = decode_graph_bytes(&bytes).unwrap();
        assert_eq!(decoded.roots.len(), 1);
        assert_eq!(decoded, graph);
    }

    #[test]
    fn bytes_without_the_codec_header_are_rejected() {
        let mut bytes = encode_graph_bytes(&graph()).unwrap();
        bytes[0] = b'X';
        assert!(
            decode_graph_bytes(&bytes)
                .unwrap_err()
                .message
                .contains("unknown header")
        );
        assert!(decode_graph_bytes(b"").is_err());
    }

    #[test]
    fn payloads_that_decompress_past_the_cap_are_rejected() {
        let oversized = vec![b' '; MAX_DECOMPRESSED_GRAPH_BYTES as usize + 1];
        let error = decode_graph_bytes(&framed(&oversized)).unwrap_err();
        assert_eq!(
            error.kind,
            crate::error::PostgresErrorKind::ResourceExhausted
        );
    }

    #[test]
    fn corrupt_and_invalid_payloads_are_rejected() {
        assert!(decode_graph_bytes(b"SCG1not gzip").is_err());
        assert!(decode_graph_bytes(&framed(b"{}")).is_err());
    }
}
