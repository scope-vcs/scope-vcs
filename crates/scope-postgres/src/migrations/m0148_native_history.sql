CREATE TABLE scope_vcs_history_segments (
    repo_id text NOT NULL,
    zone_id text NOT NULL,
    incarnation_id text NOT NULL,
    first_seq bigint NOT NULL CHECK (first_seq > 0),
    last_seq bigint NOT NULL CHECK (last_seq >= first_seq),
    digest text NOT NULL CHECK (length(digest) = 64),
    slab_id text NOT NULL,
    object_key text NOT NULL UNIQUE,
    key_version integer NOT NULL CHECK (key_version > 0),
    stored_bytes bigint NOT NULL CHECK (stored_bytes > 0),
    evicted boolean NOT NULL DEFAULT false,
    PRIMARY KEY (repo_id, zone_id, first_seq),
    UNIQUE (repo_id, zone_id, last_seq),
    FOREIGN KEY (repo_id, zone_id) REFERENCES scope_vcs_zone_frontiers ON DELETE CASCADE
);

CREATE FUNCTION scope_vcs_release_segment() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO scope_vcs_pending_slabs
        (object_key, repo_id, incarnation_id, zone_id, slab_id, created_at_unix)
    VALUES (OLD.object_key, OLD.repo_id, OLD.incarnation_id, OLD.zone_id, OLD.slab_id,
            EXTRACT(EPOCH FROM now())::bigint);
    RETURN OLD;
END
$$;

CREATE TRIGGER scope_vcs_release_history_segment
    AFTER DELETE ON scope_vcs_history_segments
    FOR EACH ROW EXECUTE FUNCTION scope_vcs_release_segment();

ALTER TABLE scope_vcs_delta_log ADD COLUMN archived_ops_hash bytea;

CREATE VIEW scope_vcs_history WITH (security_invoker = true) AS
    SELECT d.repo_id, d.zone_id, d.zone_seq, d.repo_seq, d.change_id, d.parent_seq,
           d.author_id, d.message, d.occurred_at_unix, d.has_other_zones,
           CASE WHEN d.archived_ops_hash IS NULL THEN d.ops_json ELSE (
               SELECT CASE WHEN sha256(convert_to(rebuilt.ops::text, 'UTF8')) = d.archived_ops_hash
                           THEN rebuilt.ops
                           ELSE jsonb_build_object('invalid_history_index', d.zone_seq)
                      END
               FROM (
                   SELECT COALESCE(jsonb_agg(
                       CASE WHEN v.deleted THEN jsonb_build_object('op', 'delete', 'path', v.path)
                            ELSE jsonb_build_object('op', 'upsert', 'path', v.path,
                                 'mode', CASE v.mode WHEN 0 THEN 33188 WHEN 1 THEN 33261 ELSE 40960 END,
                                 'object_id', v.object_id, 'size_bytes', v.size_bytes)
                       END ORDER BY v.path COLLATE "C"
                   ), '[]'::jsonb) AS ops
                   FROM scope_vcs_path_versions v
                   WHERE v.repo_id = d.repo_id AND v.zone_id = d.zone_id AND v.zone_seq = d.zone_seq
               ) rebuilt
           ) END AS ops_json
    FROM scope_vcs_delta_log d;
