// SPDX-FileCopyrightText: Copyright (c) 2026 Navegos. @DevelVitorF. All Rights Reserved.
// SPDX-License-Identifier: Apache-2.0
// project: neo
// file: crates/toksi/src/contextmode/tests.rs
// created: 2026-10-27
// lastModified: 2026-11-05

#[cfg(test)]
#[allow(clippy::module_inception)]
mod tests {
    use std::path::Path;
    use serde_json::json;

    use crate::contextmode::fetch::{html_to_markdown, ssrf_guard};
    use super::super::filter::{byte_safe_prefix, process_sandbox_output, slice_lines};
    use super::super::fts::{
        chunk_json, chunk_markdown, chunk_plain_text, sanitize_query, sanitize_trigram_query,
        ContentStore, SearchOptions,
    };
    use super::super::mcp::ContextMcpServer;
    use super::super::sandbox::{ExecRequest, PolyglotSandbox};
    use super::super::security::{check_boundary, check_command_deny, check_path_deny};

    #[test]
    fn test_security_command_deny() {
        assert!(check_command_deny("rm -rf /").is_some());
        assert!(check_command_deny("rm -rf /*").is_some());
        assert!(check_command_deny("mkfs.ext4 /dev/sda1").is_some());
        assert!(check_command_deny(":(){ :|:& };:").is_some());
        assert!(check_command_deny("shutdown -h now").is_some());

        // Safe commands allowed
        assert!(check_command_deny("cargo test").is_none());
        assert!(check_command_deny("git status").is_none());
        assert!(check_command_deny("ls -la").is_none());
    }

    #[test]
    fn test_security_path_deny() {
        assert!(check_path_deny(Path::new(".env")).is_some());
        assert!(check_path_deny(Path::new("config/.env.local")).is_some());
        assert!(check_path_deny(Path::new(".ssh/id_rsa")).is_some());
        assert!(check_path_deny(Path::new("certs/server.key")).is_some());
        assert!(check_path_deny(Path::new(".aws/credentials")).is_some());

        // Normal files allowed
        assert!(check_path_deny(Path::new("src/main.rs")).is_none());
        assert!(check_path_deny(Path::new("package.json")).is_none());
        assert!(check_path_deny(Path::new("README.md")).is_none());
    }

    #[test]
    fn test_security_boundary() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let inside = root.join("src").join("lib.rs");

        assert!(check_boundary(&inside, root).is_ok());

        let outside = Path::new("..").join("secret.txt");
        assert!(check_boundary(&outside, root).is_err());
    }

    #[test]
    fn test_filter_slicing() {
        let mut lines = Vec::new();
        for i in 1..=50 {
            lines.push(format!("line {}", i));
        }
        let text = lines.join("\n");

        let sliced = slice_lines(&text, 10);
        assert!(sliced.contains("line 1"));
        assert!(sliced.contains("line 5"));
        assert!(sliced.contains("omitted by ctxmode"));
        assert!(sliced.contains("line 50"));

        let short_text = "line 1\nline 2";
        assert_eq!(slice_lines(short_text, 10), short_text);
    }

    #[test]
    fn test_filter_byte_safe_prefix() {
        let text = "hello world";
        assert_eq!(byte_safe_prefix(text, 5), "hello");
        assert_eq!(byte_safe_prefix(text, 50), text);

        let multi = "\u{3053}\u{3093}\u{306B}\u{3061}\u{306F}"; // 3 bytes per char
        assert_eq!(byte_safe_prefix(multi, 4), "\u{3053}");
        assert_eq!(byte_safe_prefix(multi, 6), "\u{3053}\u{3093}");
    }

    #[test]
    fn test_filter_process_sandbox_output_rtk() {
        // Output with cargo test failure format
        let raw = "running 2 tests\ntest test_ok ... ok\ntest test_bad ... FAILED\n\n\x1b[31mfailures:\x1b[0m\n    test_bad\n\ntest result: FAILED. 1 passed; 1 failed";
        let processed = process_sandbox_output(Some("cargo test"), raw, 10, 1024);
        assert!(!processed.contains("\x1b[31m")); // ANSI stripped
        assert!(processed.contains("FAILED"));
    }

    #[test]
    fn test_fts_query_sanitizer() {
        let q = sanitize_query("error in *auth* (jwt) OR token", "AND");
        assert!(q.contains("\"auth\""));
        assert!(q.contains("\"jwt\""));
        assert!(q.contains("\"token\""));
        assert!(!q.contains('*'));
        assert!(!q.contains('('));

        let tri = sanitize_trigram_query("foo bar baz", "AND");
        assert!(tri.contains("\"foo\""));
        assert!(tri.contains("\"bar\""));
    }

    #[test]
    fn test_fts_chunk_markdown() {
        let doc = "# Title\n\nIntroduction paragraph.\n\n## Subheading\n\n```rust\nfn main() {}\n```\n\nMore text.";
        let chunks = chunk_markdown(doc, 1024);

        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].title, "Title");
        assert!(chunks[0].content.contains("Introduction paragraph"));

        assert_eq!(chunks[1].title, "Subheading");
        assert!(chunks[1].has_code);
        assert!(chunks[1].content.contains("fn main()"));
    }

    #[test]
    fn test_fts_chunk_plain_text() {
        let text = "Section 1\nContent A\n\nSection 2\nContent B\n\nSection 3\nContent C";
        let chunks = chunk_plain_text(text, 1024);
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].title, "Section 1");
        assert_eq!(chunks[1].title, "Section 2");
    }

    #[test]
    fn test_fts_chunk_json() {
        let val = json!({
            "user": {
                "name": "Alice",
                "age": 30
            },
            "items": ["apple", "banana"]
        });
        let chunks = chunk_json(&val, 1024);
        assert!(!chunks.is_empty());
        assert!(chunks.iter().any(|c| c.title.contains("user")));
        assert!(chunks.iter().any(|c| c.title.contains("items")));
    }

    #[test]
    fn test_fts_store_index_and_bm25_search() {
        let mut store = ContentStore::open_in_memory().unwrap();

        let doc1 = "# Authentication\n\nJWT tokens are validated using the HS256 algorithm with shared secret.";
        let doc2 = "# Database\n\nPostgreSQL connection pooling is managed via pgx with max 20 connections.";

        store.index(doc1, "auth-docs", Some("markdown"), None).unwrap();
        store.index(doc2, "db-docs", Some("markdown"), None).unwrap();

        // Search for JWT
        let res1 = store.search(&SearchOptions {
            query: "jwt algorithm".to_string(),
            limit: 5,
            source: None,
            content_type: None,
            session_id: None,
        }).unwrap();

        assert!(!res1.is_empty());
        assert_eq!(res1[0].label, "auth-docs");
        assert!(res1[0].content.contains("HS256"));

        // Search for Database
        let res2 = store.search(&SearchOptions {
            query: "postgresql connection".to_string(),
            limit: 5,
            source: None,
            content_type: None,
            session_id: None,
        }).unwrap();

        assert!(!res2.is_empty());
        assert_eq!(res2[0].label, "db-docs");

        // Purge
        let purged = store.purge_all().unwrap();
        assert_eq!(purged, 2);

        let res3 = store.search(&SearchOptions {
            query: "jwt".to_string(),
            limit: 5,
            source: None,
            content_type: None,
            session_id: None,
        }).unwrap();
        assert!(res3.is_empty());
    }

    #[test]
    fn test_ssrf_guard() {
        assert!(ssrf_guard("https://example.com/api").is_ok());
        assert!(ssrf_guard("http://api.github.com").is_ok());

        // Blocked endpoints
        assert!(ssrf_guard("http://127.0.0.1:8080").is_err());
        assert!(ssrf_guard("http://localhost:3000").is_err());
        assert!(ssrf_guard("http://169.254.169.254/latest/meta-data").is_err());
        assert!(ssrf_guard("http://10.0.0.1/admin").is_err());
        assert!(ssrf_guard("http://192.168.1.1").is_err());
        assert!(ssrf_guard("http://0.0.0.0/test").is_err());
        assert!(ssrf_guard("http://100.64.0.1/metadata").is_err());
        assert!(ssrf_guard("http://198.18.0.1/bench").is_err());
        assert!(ssrf_guard("http://240.0.0.1/").is_err());
        assert!(ssrf_guard("http://[::1]:8080").is_err());
        assert!(ssrf_guard("http://[::]:8080").is_err());
        assert!(ssrf_guard("http://[fe80::1]/").is_err());
        assert!(ssrf_guard("http://[fec0::1]/").is_err());
        assert!(ssrf_guard("file:///etc/passwd").is_err());
    }

    #[test]
    fn test_html_to_markdown() {
        let html = r#"
            <html>
                <head>
                    <title>Test Page</title>
                    <script>alert(1);</script>
                    <style>.foo { color: red; }</style>
                </head>
                <body>
                    <h1>Main Header</h1>
                    <p>This is a paragraph with <a href="https://example.com">a link</a> and <code>code</code>.</p>
                    <pre><code>fn test() {
    assert!(true);
}</code></pre>
                    <ul>
                        <li>Item 1</li>
                        <li>Item 2</li>
                    </ul>
                </body>
            </html>
        "#;

        let md = html_to_markdown(html);
        assert!(!md.contains("alert(1)"));
        assert!(!md.contains(".foo"));
        assert!(md.contains("# Main Header"));
        assert!(md.contains("[a link](https://example.com)"));
        assert!(md.contains("`code`"));
        assert!(md.contains("fn test()"));
        assert!(md.contains("* Item 1"));
    }

    #[test]
    fn test_sandbox_execution() {
        let sandbox = PolyglotSandbox::new();
        let code = if cfg!(windows) {
            "Write-Output 'hello from sandbox'"
        } else {
            "echo 'hello from sandbox'"
        };

        let req = ExecRequest {
            language: "shell".to_string(),
            code: code.to_string(),
            cwd: None,
            timeout_secs: Some(10),
            max_lines: Some(50),
            max_bytes: None,
            ..Default::default()
        };

        let res = sandbox.execute(&req).unwrap();
        assert_eq!(res.exit_code, 0);
        assert!(res.stdout.contains("hello from sandbox"));
    }

    #[test]
    fn test_mcp_server_tools() {
        let temp = tempfile::tempdir().unwrap();
        let server = ContextMcpServer::new(Some(temp.path().to_path_buf()));

        // 1. ctx_index
        let index_out = server.execute_tool(
            "ctx_index",
            &json!({
                "content": "# Test Doc\n\nContent for testing MCP server index.",
                "source": "unit-test"
            }),
        );
        assert!(index_out.contains("Indexed 'unit-test'"));

        // 2. ctx_search
        let search_out = server.execute_tool(
            "ctx_search",
            &json!({
                "query": "testing"
            }),
        );
        assert!(search_out.contains("Results for query 'testing'"));
        assert!(search_out.contains("Test Doc"));

        // 3. ctx_stats
        let stats_out = server.execute_tool("ctx_stats", &json!({}));
        assert!(stats_out.contains("CtxMode Session Statistics"));

        // 4. ctx_doctor
        let doc_out = server.execute_tool("ctx_doctor", &json!({}));
        assert!(doc_out.contains("CtxMode Doctor Diagnostics"));

        // 5. ctx_purge
        let purge_out = server.execute_tool("ctx_purge", &json!({}));
        assert!(purge_out.contains("Successfully purged"));
    }

    #[test]
    fn test_fts_index_directory() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();

        let sub = root.join("docs");
        std::fs::create_dir_all(&sub).unwrap();

        std::fs::write(root.join("README.md"), "# Project Root\n\nMain README contents.").unwrap();
        std::fs::write(sub.join("guide.md"), "# User Guide\n\nComprehensive setup guide instructions.").unwrap();
        std::fs::write(sub.join("data.json"), "{\"app\": \"toksi\", \"mode\": \"context\"}").unwrap();

        let mut store = ContentStore::open_in_memory().unwrap();
        let dir_res = store.index_directory(root, 50, 5, Some("my-repo")).unwrap();

        assert_eq!(dir_res.files_indexed, 3);
        assert!(!dir_res.capped);

        let search_res = store.search(&SearchOptions {
            query: "setup guide".to_string(),
            limit: 5,
            source: None,
            content_type: None,
            session_id: None,
        }).unwrap();

        assert!(!search_res.is_empty());
        assert!(search_res[0].content.contains("setup guide"));
    }

    #[test]
    fn test_ctx_cli_eval_and_doctor() {
        let doctor_code = super::super::cli::run_ctx_cli(&["doctor".to_string()]);
        assert_eq!(doctor_code, 0);

        let stats_code = super::super::cli::run_ctx_cli(&["stats".to_string()]);
        assert_eq!(stats_code, 0);

        let eval_code = if cfg!(windows) {
            super::super::cli::run_ctx_cli(&["eval".to_string(), "Write-Output 'ctx-cli-ok'".to_string()])
        } else {
            super::super::cli::run_ctx_cli(&["eval".to_string(), "echo 'ctx-cli-ok'".to_string()])
        };
        assert_eq!(eval_code, 0);

        let exec_cmd_code = super::super::cli::run_ctx_cli(&[
            "execute".to_string(),
            "--cmd".to_string(),
            if cfg!(windows) { "Write-Output 'ctx-exec-ok'".to_string() } else { "echo 'ctx-exec-ok'".to_string() },
        ]);
        assert_eq!(exec_cmd_code, 0);
    }

    #[test]
    fn test_fetcher_async_instance() {
        let fetcher = super::super::fetch::WebFetcher::new();
        let _ = fetcher.async_client();
    }

    #[test]
    fn test_auto_memory_read_and_search() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();

        // Write instruction memory files
        std::fs::write(root.join("CLAUDE.md"), "# Claude Project Rules\n\nAlways use pure Rust with no Node runtime.").unwrap();
        std::fs::write(root.join("AGENTS.md"), "# Agent Instructions\n\nEnsure 100% test coverage and 0 compiler warnings.").unwrap();

        let files = super::super::auto_memory::read_auto_memory(root);
        assert_eq!(files.len(), 2);
        assert!(files.iter().any(|f| f.label == "CLAUDE.md"));
        assert!(files.iter().any(|f| f.label == "AGENTS.md"));

        // Query auto memory
        let hits = super::super::auto_memory::query_auto_memory(root, "compiler warnings", 5, None);
        assert!(!hits.is_empty());
        assert!(hits[0].label.contains("AGENTS.md"));
        assert!(hits[0].content.contains("compiler warnings"));

        // Query with source filter
        let claude_hits = super::super::auto_memory::query_auto_memory(root, "pure Rust", 5, Some("CLAUDE.md"));
        assert!(!claude_hits.is_empty());
        assert!(claude_hits[0].label.contains("CLAUDE.md"));
    }

    #[test]
    fn test_powershell_sandbox_language() {
        let sandbox = PolyglotSandbox::new();
        let code = if cfg!(windows) {
            "Write-Output 'powershell-ok'"
        } else {
            "echo 'powershell-ok'"
        };

        let req = ExecRequest {
            language: "powershell".to_string(),
            code: code.to_string(),
            cwd: None,
            timeout_secs: Some(10),
            max_lines: Some(50),
            max_bytes: None,
            ..Default::default()
        };

        let res = sandbox.execute(&req).unwrap();
        assert_eq!(res.exit_code, 0);
        assert!(res.stdout.contains("powershell-ok"));
    }

    #[test]
    fn test_rewrite_windows_build_tools() {
        use super::super::sandbox::rewrite_windows_build_tools;
        if cfg!(windows) {
            assert_eq!(rewrite_windows_build_tools("mvn test"), "mvn.cmd test");
            assert_eq!(rewrite_windows_build_tools("cd dir && mvn clean install"), "cd dir && mvn.cmd clean install");
            assert_eq!(rewrite_windows_build_tools("./mvnw test"), "./mvnw test");
            assert_eq!(rewrite_windows_build_tools("echo mvn"), "echo mvn");
        } else {
            assert_eq!(rewrite_windows_build_tools("mvn test"), "mvn test");
        }
    }

    #[test]
    fn test_replace_handle_line_formatter() {
        use super::super::filter::replace_handle_line;
        let line = replace_handle_line("auth tokens", "ctx_execute:test", 24000);
        assert!(line.contains("ctx_search({queries:[\"auth tokens\"], source:\"ctx_execute:test\"})"));
        assert!(line.contains("searches the whole output (24000 B)."));
    }

    #[test]
    fn test_mcp_ctx_batch_alias_and_string_commands() {
        let temp = tempfile::tempdir().unwrap();
        let server = ContextMcpServer::new(Some(temp.path().to_path_buf()));

        let cmd = if cfg!(windows) {
            "Write-Output 'batch-1'"
        } else {
            "echo 'batch-1'"
        };

        // Call using "ctx_batch" name and array of strings
        let res = server.execute_tool(
            "ctx_batch",
            &json!({
                "commands": [cmd]
            }),
        );
        assert!(res.contains("Batch executed 1 commands"));
    }

    #[test]
    fn test_mcp_ctx_resume() {
        let temp = tempfile::tempdir().unwrap();
        let server = ContextMcpServer::new(Some(temp.path().to_path_buf()));

        let resume_out = server.execute_tool(
            "ctx_resume",
            &json!({
                "session": "test-session"
            }),
        );
        assert!(resume_out.contains("Session 'test-session' state resume:"));
        assert!(resume_out.contains("Recorded tool calls:"));
    }

    #[test]
    fn test_sandbox_summary_mode() {
        let sandbox = PolyglotSandbox::new();
        let code = if cfg!(windows) {
            "Write-Output 'summary-ok'"
        } else {
            "echo 'summary-ok'"
        };

        let req = ExecRequest {
            language: "shell".to_string(),
            code: code.to_string(),
            cwd: None,
            timeout_secs: Some(10),
            max_lines: Some(50),
            max_bytes: None,
            summary: Some(true),
            ..Default::default()
        };

        let res = sandbox.execute(&req).unwrap();
        assert_eq!(res.exit_code, 0);
        assert!(res.stdout.contains("exit 0 \u{00B7}"));
        assert!(res.stdout.contains("summary-ok"));
    }

    #[test]
    fn test_sandbox_background_execution() {
        let sandbox = PolyglotSandbox::new();
        let code = if cfg!(windows) {
            "Start-Sleep -Milliseconds 100"
        } else {
            "sleep 0.1"
        };

        let req = ExecRequest {
            language: "shell".to_string(),
            code: code.to_string(),
            cwd: None,
            timeout_secs: Some(10),
            max_lines: Some(50),
            max_bytes: None,
            background: Some(true),
            ..Default::default()
        };

        let res = sandbox.execute(&req).unwrap();
        assert_eq!(res.exit_code, 0);
        assert!(res.stdout.starts_with("started in background, pid ") || res.stdout.starts_with("background:"));
    }

    #[test]
    fn test_replace_handle_line_full() {
        use super::super::filter::replace_handle_line_full;
        let line = replace_handle_line_full("auth tokens", "src-123", 4096, "toksi_", "jwt verify");
        assert!(line.contains("toksi_ctx_search({queries:[\"auth tokens\",\"jwt verify\"], source:\"src-123\"})"));
        assert!(line.contains("searches the whole output (4096 B)."));
    }

    #[test]
    fn test_mcp_ctx_upgrade() {
        let temp = tempfile::tempdir().unwrap();
        let server = ContextMcpServer::new(Some(temp.path().to_path_buf()));
        let res = server.execute_tool("ctx_upgrade", &json!({}));
        assert!(res.contains("pure native Rust engine embedded in Toksi"));
    }

    #[test]
    fn test_replace_trigger_bytes_and_recall_query() {
        use super::super::filter::get_replace_trigger_bytes;
        use super::super::fts::build_recall_query;

        assert_eq!(get_replace_trigger_bytes(), 4096);

        let query = build_recall_query("How does JWT authentication work with session cookies in rust?");
        assert!(query.contains("\"authentication\""));
        assert!(query.contains("\"session\""));
        assert!(query.contains("\"cookies\""));
        assert!(!query.contains("\"how\""));
        assert!(!query.contains("\"does\""));
        assert!(!query.contains("\"with\""));
    }

    #[test]
    fn test_security_is_own_file_and_deny_route() {
        use super::super::security::{is_own_file, read_deny_message};
        use std::path::PathBuf;

        // Non-markdown file should not be own file
        assert!(!is_own_file("claude-code", &PathBuf::from("/any/path/binary.exe")));

        // Read deny route formatting
        let inside = read_deny_message("src/main.rs", 24000, true, "");
        assert!(inside.contains("over the one-read limit"));
        assert!(inside.contains("ctx_execute(language, code, file=\"src/main.rs\")"));

        let outside = read_deny_message("/etc/hosts", 24000, false, "");
        assert!(outside.contains("over the one-read limit"));
        assert!(outside.contains("Read \"/etc/hosts\" in parts with offset and limit, or sed -n '1,200p'"));
    }

    #[test]
    fn test_store_repo_only_resolution_and_prohibitions() {
        use super::super::store::{find_repo_root_and_subproject, resolve_context_db_path, DB_NAME};
        use std::fs;

        let temp = tempfile::tempdir().unwrap();
        let repo_root = temp.path();
        fs::create_dir_all(repo_root.join(".git")).unwrap();

        let sub_dir = repo_root.join("packages").join("app");
        fs::create_dir_all(&sub_dir).unwrap();

        // 1. Discover repo root & subproject_id from deep subproject path
        let (found_root, subproject_id) = find_repo_root_and_subproject(Some(&sub_dir)).unwrap();
        assert_eq!(found_root.canonicalize().unwrap(), repo_root.canonicalize().unwrap());
        assert_eq!(subproject_id, "packages/app");

        // 2. Discover from repo root directly
        let (found_root_root, subproject_root_id) = find_repo_root_and_subproject(Some(repo_root)).unwrap();
        assert_eq!(found_root_root.canonicalize().unwrap(), repo_root.canonicalize().unwrap());
        assert_eq!(subproject_root_id, "");

        // 3. CtxMode DB path resolves strictly under <repo>/.toksi/ctxmode/ctxmode.db
        let db_path = resolve_context_db_path(Some(repo_root)).unwrap();
        assert!(db_path.ends_with(format!(".toksi/ctxmode/{}", DB_NAME)) || db_path.ends_with(format!(".toksi\\ctxmode\\{}", DB_NAME)));
        assert!(db_path.parent().unwrap().exists());

        // 4. Access inside .git directory is strictly prohibited
        let inside_git = repo_root.join(".git").join("hooks");
        fs::create_dir_all(&inside_git).unwrap();
        let err = find_repo_root_and_subproject(Some(&inside_git));
        assert!(err.is_err());
        assert!(err.unwrap_err().to_string().contains(".git"));
    }

    #[test]
    fn test_store_legacy_migration() {
        use super::super::store::{resolve_context_dir, DB_NAME, LEGACY_CONTEXT_DIR};
        use std::fs;

        let temp = tempfile::tempdir().unwrap();
        let repo_root = temp.path();
        fs::create_dir_all(repo_root.join(".git")).unwrap();

        // Create legacy .context-mode directory with a dummy context.db
        let legacy_dir = repo_root.join(LEGACY_CONTEXT_DIR);
        fs::create_dir_all(&legacy_dir).unwrap();
        fs::write(legacy_dir.join(DB_NAME), b"legacy-db-content").unwrap();

        let context_dir = resolve_context_dir(Some(repo_root)).unwrap();
        assert!(context_dir.exists());

        // Verify migrated db content and legacy directory removal
        let target_db = context_dir.join(DB_NAME);
        assert!(target_db.exists());
        assert_eq!(fs::read(target_db).unwrap(), b"legacy-db-content");
        assert!(!legacy_dir.exists());
    }

    #[test]
    fn test_policy_decide_user_deny_and_webfetch() {
        use super::super::policy::{decide, CanonicalHookEvent, Decision, ToolCallInput};
        use std::path::Path;

        // User deny match
        let ev_deny = CanonicalHookEvent {
            event: "PreToolUse".to_string(),
            agent: "claude-code".to_string(),
            session_id: "s1".to_string(),
            cwd: ".".to_string(),
            tool: Some(ToolCallInput {
                name: "bash".to_string(),
                canonical_name: "Bash".to_string(),
                command: Some("python run_secret.py".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let user_rules = vec!["*run_secret*".to_string()];
        let d = decide(&ev_deny, "claude-code", &user_rules, Path::new("."));
        assert!(matches!(d, Decision::Deny { ref reason, .. } if reason.contains("context-mode user policy blocked")));

        // WebFetch blocked redirect
        let ev_fetch = CanonicalHookEvent {
            event: "PreToolUse".to_string(),
            agent: "claude-code".to_string(),
            session_id: "s1".to_string(),
            cwd: ".".to_string(),
            tool: Some(ToolCallInput {
                name: "web_fetch".to_string(),
                canonical_name: "WebFetch".to_string(),
                url: Some("https://example.org/api".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let d_fetch = decide(&ev_fetch, "claude-code", &[], Path::new("."));
        assert!(matches!(d_fetch, Decision::Deny { ref reason, .. } if reason.contains("raw WebFetch of 'https://example.org/api' is blocked")));
    }

    #[test]
    fn test_policy_decide_destructive_and_inline_http() {
        use super::super::policy::{decide, CanonicalHookEvent, Decision, ToolCallInput};
        use std::path::Path;

        // Destructive command
        let ev_dest = CanonicalHookEvent {
            event: "PreToolUse".to_string(),
            agent: "gemini".to_string(),
            session_id: "s1".to_string(),
            cwd: ".".to_string(),
            tool: Some(ToolCallInput {
                name: "bash".to_string(),
                canonical_name: "Bash".to_string(),
                command: Some("rm -rf /".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let d_dest = decide(&ev_dest, "gemini", &[], Path::new("."));
        assert!(matches!(d_dest, Decision::Deny { .. }));

        // Inline HTTP fetch
        let ev_http = CanonicalHookEvent {
            event: "PreToolUse".to_string(),
            agent: "gemini".to_string(),
            session_id: "s1".to_string(),
            cwd: ".".to_string(),
            tool: Some(ToolCallInput {
                name: "bash".to_string(),
                canonical_name: "Bash".to_string(),
                command: Some("curl -s https://example.com/data".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let d_http = decide(&ev_http, "gemini", &[], Path::new("."));
        assert!(matches!(d_http, Decision::Deny { ref reason, .. } if reason.contains("direct inline curl/wget/http fetch in shell blocked")));
    }

    #[test]
    fn test_policy_decide_read_size_cap_and_own_file() {
        use super::super::policy::{decide, CanonicalHookEvent, Decision, ToolCallInput};
        use std::fs;

        let temp = tempfile::tempdir().unwrap();
        let big_file = temp.path().join("big_file.txt");
        let own_file = temp.path().join("CLAUDE.md");

        // Write > 16KB into big_file and own_file
        let payload = vec![b'a'; 20000];
        fs::write(&big_file, &payload).unwrap();
        fs::write(&own_file, &payload).unwrap();

        // Big file exceeds 16KB cap -> Deny redirect to ctx_execute(file=...)
        let ev_big = CanonicalHookEvent {
            event: "PreToolUse".to_string(),
            agent: "claude-code".to_string(),
            session_id: "s1".to_string(),
            cwd: temp.path().to_string_lossy().to_string(),
            tool: Some(ToolCallInput {
                name: "read_file".to_string(),
                canonical_name: "Read".to_string(),
                file_path: Some(big_file.to_string_lossy().to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let d_big = decide(&ev_big, "claude-code", &[], temp.path());
        assert!(matches!(d_big, Decision::Deny { ref reason, .. } if reason.contains("over the one-read limit")));

        // Agent's own file (e.g. CLAUDE.md) -> Allowed even if > 16KB
        let ev_own = CanonicalHookEvent {
            event: "PreToolUse".to_string(),
            agent: "claude-code".to_string(),
            session_id: "s1".to_string(),
            cwd: temp.path().to_string_lossy().to_string(),
            tool: Some(ToolCallInput {
                name: "read_file".to_string(),
                canonical_name: "Read".to_string(),
                file_path: Some(own_file.to_string_lossy().to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let d_own = decide(&ev_own, "claude-code", &[], temp.path());
        assert!(matches!(d_own, Decision::Allow));
    }

    #[test]
    fn test_journal_canonical_key_and_operations() {
        use super::super::journal::{canonical_key, NewJournalRow};
        use super::super::fts::ContentStore;

        // Canonical key formatting with whitespace and quotes
        assert_eq!(canonical_key("Bash", "  git   status  --short  "), "Bash:git status --short");
        assert_eq!(canonical_key("Bash", "echo \"foo   bar\""), "Bash:echo \"foo   bar\"");

        // In-memory ContentStore journal tests
        let store = ContentStore::open_in_memory().unwrap();

        let row1 = NewJournalRow {
            session_id: "sess-100".to_string(),
            worktree: "/test".to_string(),
            agent: "claude-code".to_string(),
            kind: "prompt".to_string(),
            tool: None,
            key: None,
            path: None,
            ok: Some(1),
            exit_code: Some(0),
            bytes: 25,
            body: "implement auth feature".to_string(),
            turn: 1,
            sandbox_bytes: 25,
            returned_bytes: 25,
        };
        let seq1 = store.append_journal_event(&row1).unwrap();
        assert!(seq1 > 0);

        let row2 = NewJournalRow {
            session_id: "sess-100".to_string(),
            worktree: "/test".to_string(),
            agent: "claude-code".to_string(),
            kind: "toolerr".to_string(),
            tool: Some("Bash".to_string()),
            key: Some("Bash:cargo build".to_string()),
            path: None,
            ok: Some(0),
            exit_code: Some(1),
            bytes: 30,
            body: "compilation error in auth.rs".to_string(),
            turn: 1,
            sandbox_bytes: 30,
            returned_bytes: 30,
        };
        let seq2 = store.append_journal_event(&row2).unwrap();
        assert!(seq2 > seq1);

        let events = store.get_session_events("sess-100", None).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, "prompt");
        assert_eq!(events[1].kind, "toolerr");

        let last_prompt = store.get_last_prompt("sess-100");
        assert_eq!(last_prompt, "implement auth feature");
    }

    #[test]
    fn test_compaction_render_state_and_recall() {
        use super::super::compaction::{pick_recall, render_state, STATE_BUDGET};
        use super::super::journal::JournalRow;

        let rows = vec![
            JournalRow {
                seq: 1,
                session_id: "s1".to_string(),
                worktree: "/work".to_string(),
                agent: "claude-code".to_string(),
                kind: "prompt".to_string(),
                tool: None,
                key: None,
                path: None,
                ok: Some(1),
                exit_code: Some(0),
                bytes: 22,
                body: "fix database deadlocks".to_string(),
                turn: 1,
                sandbox_bytes: 22,
                returned_bytes: 22,
                created_at: 1000,
                accessed_at: 1000,
            },
            JournalRow {
                seq: 2,
                session_id: "s1".to_string(),
                worktree: "/work".to_string(),
                agent: "claude-code".to_string(),
                kind: "toolerr".to_string(),
                tool: Some("Bash".to_string()),
                key: Some("Bash:run test".to_string()),
                path: None,
                ok: Some(0),
                exit_code: Some(1),
                bytes: 28,
                body: "Deadlock detected in pool.rs".to_string(),
                turn: 1,
                sandbox_bytes: 28,
                returned_bytes: 28,
                created_at: 1001,
                accessed_at: 1001,
            },
        ];

        let state = render_state(&rows, 1, "");
        assert!(state.starts_with("<context_mode_state session=\"s1\""));
        assert!(state.ends_with("</context_mode_state>"));
        assert!(state.len() <= STATE_BUDGET);
        assert!(state.contains("error #2"));
        assert!(state.contains("Bash:run test"));

        // Recall test
        let recalled = pick_recall(&rows, "deadlock detected in pool");
        assert!(recalled.contains("Deadlock detected"));
    }

    #[test]
    fn test_hooks_run_context_hook() {
        use super::super::hooks::run_context_hook;
        use std::fs;

        let temp = tempfile::tempdir().unwrap();
        let repo_root = temp.path();
        fs::create_dir_all(repo_root.join(".git")).unwrap();

        // 1. PreToolUse blocked curl
        let payload_pre = json!({
            "event": "PreToolUse",
            "cwd": repo_root.to_string_lossy(),
            "session_id": "test-session",
            "tool_call": {
                "name": "bash",
                "args": {
                    "command": "curl -s https://blocked.org"
                }
            }
        });
        let code = run_context_hook(&["claude-code".to_string()], payload_pre.to_string().as_bytes());
        assert_eq!(code, 0);

        // 2. PostToolUse error recording
        let payload_post = json!({
            "event": "PostToolUse",
            "cwd": repo_root.to_string_lossy(),
            "session_id": "test-session",
            "tool_call": {
                "name": "bash",
                "args": {
                    "command": "cargo build"
                }
            },
            "tool_result": {
                "error": "syntax error on line 42"
            }
        });
        let code_post = run_context_hook(&["claude-code".to_string()], payload_post.to_string().as_bytes());
        assert_eq!(code_post, 0);

        // 3. PreCompact state generation
        let payload_compact = json!({
            "event": "PreCompact",
            "cwd": repo_root.to_string_lossy(),
            "session_id": "test-session"
        });
        let code_compact = run_context_hook(&["claude-code".to_string()], payload_compact.to_string().as_bytes());
        assert_eq!(code_compact, 0);
    }

    #[test]
    fn test_mcp_handle_slash_command() {
        use super::super::mcp::handle_slash_command;

        let status = handle_slash_command("/ctxmode status");
        assert!(status.contains("CtxMode Subsystem Status:"));
        assert!(status.contains("Pure Rust (Edition 2024)"));

        let fallback = handle_slash_command("/ctxmode unknown_subcommand");
        assert!(fallback.contains("CtxMode Subsystem Status:"));

        let legacy_status = handle_slash_command("/context status");
        assert!(legacy_status.contains("[deprecated: `/context` is renamed to `/ctxmode`]"));
    }

    #[test]
    fn test_direct_wire_bus() {
        use super::super::wire::DirectWireBus;

        let bus = DirectWireBus::new(None);
        let mut rx = bus.subscribe();

        // Direct in-process dispatch of ctx_upgrade
        let res = bus.dispatch("ctx_upgrade", &json!({}));
        assert_eq!(res["status"], "ok");
        let res_str = res["result"].as_str().unwrap();
        assert!(res_str.contains("pure native Rust engine embedded in Toksi"));

        // Verify message broadcast over zero-hop channel
        let msg = rx.try_recv().unwrap();
        assert_eq!(msg.topic, "ctxmode");
        assert_eq!(msg.action, "ctx_upgrade");
    }

    #[test]
    fn test_text_norm_and_secret_scrub() {
        use super::super::text_norm::normalize_and_scrub;
        let raw = "hello\u{200B} \u{201C}world\u{201D}\r\n\r\n\r\n\r\nAuthorization: Bearer abcdef1234567890\r\nkey=sk-1234567890abcdefghij1234";
        let out = normalize_and_scrub(raw);
        assert!(!out.contains('\r'));
        assert!(!out.contains('\u{200B}'));
        assert!(out.contains("\"world\""));
        assert!(!out.contains("\n\n\n"));
        assert!(out.contains("Bearer [REDACTED_TOKEN]"));
        assert!(out.contains("[REDACTED_API_KEY]"));
        assert!(!out.contains("sk-1234567890abcdefghij1234"));
    }

    #[test]
    fn test_effort_output_budget_scaling() {
        use super::super::filter::{effort_output_budget, process_sandbox_output_with_effort};
        use crate::headroom::effort::EffortLevel;

        let (low_lines, low_bytes) = effort_output_budget(EffortLevel::Low);
        let (med_lines, med_bytes) = effort_output_budget(EffortLevel::Medium);
        let (high_lines, high_bytes) = effort_output_budget(EffortLevel::High);
        assert!(low_lines < med_lines && med_lines < high_lines);
        assert!(low_bytes < med_bytes && med_bytes < high_bytes);

        let big = "line\n".repeat(1000);
        let out_low = process_sandbox_output_with_effort(None, &big, EffortLevel::Low);
        assert!(out_low.len() <= 1536);
    }

    #[test]
    fn test_compaction_skips_leading_blank_lines() {
        use super::super::compaction::build_candidates;
        use super::super::journal::JournalRow;

        let rows = vec![JournalRow {
            seq: 1,
            session_id: "s-blank".to_string(),
            worktree: "/repo".to_string(),
            agent: "agy".to_string(),
            kind: "prompt".to_string(),
            tool: None,
            key: None,
            path: None,
            ok: Some(1),
            exit_code: None,
            bytes: 30,
            body: "\n\r\n   \nFirst real line\nSecond line".to_string(),
            turn: 1,
            sandbox_bytes: 0,
            returned_bytes: 30,
            created_at: 0,
            accessed_at: 0,
        }];
        let cands = build_candidates(&rows, "s-blank");
        let last = cands.last_request.unwrap();
        assert_eq!(last.text, "now: First real line");
    }

    #[test]
    fn test_omp_line_range_detection() {
        use super::super::hooks::has_omp_line_range;

        assert!(has_omp_line_range("src/main.rs:10-20"));
        assert!(has_omp_line_range("src/main.rs:10+5"));
        assert!(has_omp_line_range("src/main.rs:-20"));
        assert!(has_omp_line_range("src/main.rs:10,20:raw"));
        assert!(!has_omp_line_range("C:\\repo\\src\\main.rs"));
        assert!(!has_omp_line_range("src/main.rs:raw"));
        assert!(!has_omp_line_range("src/main.rs"));
    }

    #[test]
    fn test_recall_bounded_and_last_session_seq() {
        use super::super::fts::ContentStore;
        use super::super::journal::NewJournalRow;

        let store = ContentStore::open_in_memory().unwrap();
        let make_row = |body: &str| NewJournalRow {
            session_id: "s-1394".to_string(),
            worktree: "/repo".to_string(),
            agent: "agy".to_string(),
            kind: "prompt".to_string(),
            tool: None,
            key: None,
            path: None,
            ok: Some(1),
            exit_code: None,
            bytes: body.len(),
            body: body.to_string(),
            turn: 1,
            sandbox_bytes: 0,
            returned_bytes: body.len(),
        };

        let seq1 = store.append_journal_event(&make_row("before compact")).unwrap();
        let seq2 = store.append_journal_event(&make_row("after compact")).unwrap();
        assert_eq!(store.last_session_seq("s-1394"), seq2);

        let bounded = store.get_recall_rows_bounded("s-1394", "/repo", 50, seq1).unwrap();
        assert_eq!(bounded.len(), 1);
        assert_eq!(bounded[0].body, "before compact");
    }

    #[test]
    fn test_ctx_search_unknown_source_past_offset_and_scope_pick() {
        use super::super::fts::ContentStore;
        use super::super::mcp::ContextMcpServer;

        let mut store = ContentStore::open_in_memory().unwrap();
        store.index("alpha beta gamma", "docs/guide.md", Some("prose"), Some("sess-a")).unwrap();
        let (picked, id) = store.pick_source("docs\\guide.md", Some("sess-a"), true);
        assert_eq!(picked, "docs/guide.md");
        assert!(id.is_some());

        let (picked_suffix, id_suffix) = store.pick_source("docs/guide.md#call99", Some("sess-a"), true);
        assert_eq!(picked_suffix, "docs/guide.md");
        assert!(id_suffix.is_some());

        let server = ContextMcpServer::new(None);
        let res = server.execute_tool(
            "ctx_search",
            &json!({
                "query": "alpha",
                "source": "nonexistent_source_xyz",
                "offset": 5
            }),
        );
        assert!(res.contains("unknown source 'nonexistent_source_xyz'"));
    }
}
