use serde_json::json;
use std::collections::BTreeMap;

pub(super) type WriteBodies = BTreeMap<(&'static str, &'static str), String>;

pub(super) fn write_bodies(params: &BTreeMap<&'static str, String>) -> WriteBodies {
    let (head, commit) = (&params["head_oid"], &params["commit_oid"]);
    let revision = &params["revision_id"];
    let permissions =
        json!({ "can_push": false, "can_change_file_visibility": false, "view": "private" });
    let reply = json!({
        "body_markdown": "isolation reply",
        "client_reply_id": "isolation-reply",
        "reply_to_reply_id": null,
        "wait_after_reply": false,
    });
    let unscoped = json!({
        "POST /mcp": {
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "file_read",
                "arguments": {
                    "repo": format!("{}/{}", params["owner"], params["repo"]),
                    "path": "ops/hidden.txt",
                },
            },
        },
        "PUT /v1/account/agents": { "client_id": "unheld", "allowed": true },
        "PUT /v1/account/theme": { "expected_version": 0, "theme": null },
        "POST /v1/repos": { "name": "isolation-created" },
        "POST /v1/cli/browser-login": { "callback_url": "http://127.0.0.1:9/scope-cli-callback" },
        "POST /v1/cli/browser-login/{request_id}/exchange": {
            "request_secret": "unheld",
            "callback_code": "unheld",
        },
        "POST /v1/cli/exchange-grants/exchange": { "exchange_token": "unheld" },
        "POST /v1/cli/session/rotation": { "session_token": format!("scope_cli_{}", "0".repeat(64)) },
        "POST /v1/github/setup": { "state": "unheld", "code": "unheld" },
        "POST /v1/github/import": {
            "grant": "unheld",
            "github_repository_id": 1,
            "name": "isolation-imported",
            "keep_in_sync": true,
        },
        "POST /v1/github/import/authorize": {},
    });
    let repository = json!({
        "PUT /visibility-policy": { "require_independent_review": true },
        "POST /visibility-requests/preview": {
            "config_hash": "unheld", "files": {"default": "private"}, "reason": "isolation"
        },
        "POST /visibility-requests": {
            "config_hash": "unheld", "files": {"default": "private"}, "reason": "isolation"
        },
        "POST /visibility-requests/{request_id}/decision": { "approve": true },
        "PUT /theme/{target}": { "expected_version": 0, "theme": null },
        "PUT /home/{target}": { "expected_version": 0, "html": "<p>Isolation</p>" },
        "POST /github": {
            "grant": "unheld",
            "github_repository_id": 1,
            "acknowledge_public": false,
            "run_import_count": 0,
        },
        "POST /github/issue-import": { "view": "private" },
        "PUT /github/main-publication": { "enabled": true },
        "PUT /github/main-sync": { "enabled": true },
        "PUT /github/required-checks": { "names": ["isolation"] },
        "PUT /github/review-bot-pull-requests": { "enabled": true },
        "PUT /github/review-bots": { "bots": [{ "login": "isolation-bot", "required": false }] },
        "PUT /github/review-request-comment": { "comment": "isolation" },
        "PUT /github/run-import": { "count": 1 },
        "POST /invites": { "email": "isolation-invite@example.com", "permissions": permissions },
        "PATCH /members/{member_user_id}": { "permissions": permissions },
        "POST /push-intents": { "head_oid": head, "view": "private" },
        "POST /requests": { "name": "isolation-started", "view": "private" },
        "POST /requests/asks": { "title": "isolation ask", "text_markdown": "", "view": "private" },
    });
    let request = json!({
        "PUT /attention": { "action": "claim", "expected_activity_version": 1 },
        "PUT /presentation": { "expected_version": 0, "expected_revision_id": revision, "presentation": { "html": "<p>Isolation</p>" } },
        "PUT /invitees": { "handle": "isolation-outsider" },
        "DELETE /invitees": { "handle": "isolation-outsider" },
        "DELETE /auto-merge": { "expected_intent_id": "isolation" },
        "POST /auto-merge": { "expected_revision_id": revision, "expected_head_oid": commit },
        "POST /checks/approve": { "expected_head_oid": commit },
        "POST /change": { "name": "isolation-change" },
        "POST /links": { "resolve": [params["request_id"]], "stop_resolving": [] },
        "POST /merge": { "expected_head_oid": commit },
        "POST /ratings": { "score": 1, "reason": "isolation" },
        "POST /revision-context": {
            "operation_key": "isolation",
            "base": { "kind": "main", "review_base_oid": head },
            "expected_head_oid": commit,
            "expected_revision_id": revision,
            "expected_base_version": 1,
            "expected_parent_base_version": null,
        },
        "POST /timeline": {
            "body_markdown": "isolation",
            "client_discussion_id": "isolation",
            "anchor": null,
        },
        "POST /threads/{discussion_id}/replies": reply,
        "POST /threads/{discussion_id}/reopen-and-reply": reply,
        "PUT /threads/{discussion_id}/read": { "through_position": 1 },
        "POST /attachments/prepare": {
            "operation_id": "isolation",
            "target": { "kind": "Description", "discussion_id": null },
            "filename": "isolation.png",
            "declared_media_type": "image/png",
            "size_bytes": 1,
            "sha256": "0".repeat(64),
        },
        "POST /attachments/{attachment_id}/finish": { "upload_id": params["upload_id"], "parts": [] },
        "POST /attachments/{attachment_id}/retry": { "operation_id": "isolation" },
    });
    let mut bodies = WriteBodies::new();
    for (prefix, table) in [
        ("", unscoped),
        ("/v1/repos/{owner}/{repo}", repository),
        ("/v1/repos/{owner}/{repo}/requests/{request_id}", request),
    ] {
        for (route, body) in table.as_object().unwrap() {
            let (method, path) = route.split_once(' ').unwrap();
            let template = format!("{prefix}{path}");
            let known = scope_api_contract::routes::ROUTE_TEMPLATES
                .iter()
                .find(|known| **known == template)
                .unwrap_or_else(|| panic!("{method} {template} is not a route template"));
            let method = super::METHODS
                .iter()
                .find(|known| **known == method)
                .unwrap();
            bodies.insert((*method, *known), body.to_string());
        }
    }
    bodies
}
