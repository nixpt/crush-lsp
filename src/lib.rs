//! # crush-lsp
//!
//! Language Server Protocol implementation for Crush.
//!
//! Ported from `exosphere/crates/ai/services/lsp` ("AI Native LSP Server"), which
//! had real `tower-lsp` protocol wiring and a real hardcoded capability-completion
//! dictionary, but its "AI/ecosystem integration" layer (`JokerAssistantClient`,
//! `CSSClient`, `CESClient`, `CDSClient`) was entirely stubbed — every method
//! either returned `Ok(vec![])` or a hardcoded placeholder string like
//! `"AI-powered hover information"`. That layer is deleted here, not carried
//! over. Two things replace it, both genuinely real:
//!   - Diagnostics now come from `crush-frontend::check_source` — the actual
//!     Crush parser/compiler, not a stub security scanner.
//!   - Completion and hover come from Crush itself (see [`assist`]): the
//!     capability catalog of `crush-run caps --json` ([`catalog`]), the lexer's
//!     keyword table ([`keywords`]), and the names the document defines.
//!   - Go to definition jumps to the `fn`, `struct` or `let` in the same
//!     document ([`assist::definition`]).
//!   - Signature help ([`signature`]) names the call the cursor is in and its
//!     active argument, from the same catalog and the document's own `fn`s.
//!     A hover the server knows nothing about can be sent to a local model
//!     (`ollama::LlmClient`), only when `CRUSH_LSP_LLM_HOVER=1` is set.

pub mod assist;
pub mod catalog;
pub mod keywords;
mod ollama;
pub mod signature;

use ollama::LlmClient;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tower_lsp::jsonrpc::Result as LspResult;
use tower_lsp::lsp_types::*;
use tower_lsp::{Client, LanguageServer};

pub struct CrushLanguageServer {
    client: Client,
    documents: Arc<RwLock<HashMap<Url, String>>>,
    llm: LlmClient,
}

impl CrushLanguageServer {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            documents: Arc::new(RwLock::new(HashMap::new())),
            llm: LlmClient::new(),
        }
    }

    /// Real diagnostics via crush-frontend's actual parser/compiler — replaces
    /// the ported `CSSClient` stub, which always returned zero findings.
    fn real_diagnostics(&self, content: &str) -> Vec<Diagnostic> {
        diagnostics_for(content)
    }
}

/// The editor severity for a crush-frontend severity. `Note` (and any level a
/// newer crush-frontend adds: the enum is `#[non_exhaustive]`) is shown as
/// information, the least severe level, as crush-frontend asks of consumers.
pub fn severity_of(s: &crush_frontend::diagnostics::DiagnosticSeverity) -> DiagnosticSeverity {
    use crush_frontend::diagnostics::DiagnosticSeverity as Fe;
    match s {
        Fe::Error => DiagnosticSeverity::ERROR,
        Fe::Warning => DiagnosticSeverity::WARNING,
        Fe::Note => DiagnosticSeverity::INFORMATION,
        _ => DiagnosticSeverity::INFORMATION,
    }
}

/// The diagnostics for one document's text, from `crush_frontend::check_source`.
pub fn diagnostics_for(content: &str) -> Vec<Diagnostic> {
    match crush_frontend::check_source(content) {
        Ok((_program, compiler_diags)) => compiler_diags
            .into_iter()
            .map(|d| {
                let line = d.location.line.saturating_sub(1);
                let col = d.location.col.saturating_sub(1);
                Diagnostic {
                    range: Range {
                        start: Position {
                            line,
                            character: col,
                        },
                        end: Position {
                            line,
                            character: col + 1,
                        },
                    },
                    severity: Some(severity_of(&d.severity)),
                    code: Some(NumberOrString::String(d.code.to_string())),
                    source: Some("crush-lsp".to_string()),
                    message: match d.hint {
                        Some(hint) => format!("{} ({hint})", d.message),
                        None => d.message,
                    },
                    ..Default::default()
                }
            })
            .collect(),
        Err(e) => {
            // parse_source doesn't expose structured per-error spans through
            // this Result — surface the joined message at line 0 rather than
            // guess a location. Real, just less precise than a compiler
            // pass that succeeded.
            vec![Diagnostic {
                range: Range {
                    start: Position {
                        line: 0,
                        character: 0,
                    },
                    end: Position {
                        line: 0,
                        character: 1,
                    },
                },
                severity: Some(DiagnosticSeverity::ERROR),
                source: Some("crush-lsp".to_string()),
                message: e.to_string(),
                ..Default::default()
            }]
        }
    }
}

#[async_trait::async_trait]
impl LanguageServer for CrushLanguageServer {
    async fn initialize(&self, _params: InitializeParams) -> LspResult<InitializeResult> {
        Ok(InitializeResult {
            server_info: Some(ServerInfo {
                name: "crush-lsp".to_string(),
                version: Some(env!("CARGO_PKG_VERSION").to_string()),
            }),
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Kind(
                    TextDocumentSyncKind::FULL,
                )),
                completion_provider: Some(CompletionOptions {
                    resolve_provider: Some(false),
                    trigger_characters: Some(vec![".".to_string()]),
                    ..Default::default()
                }),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                definition_provider: Some(OneOf::Left(true)),
                signature_help_provider: Some(SignatureHelpOptions {
                    trigger_characters: Some(vec!["(".to_string(), ",".to_string()]),
                    retrigger_characters: Some(vec![")".to_string()]),
                    work_done_progress_options: Default::default(),
                }),
                diagnostic_provider: Some(DiagnosticServerCapabilities::Options(
                    DiagnosticOptions {
                        identifier: Some("crush-lsp".to_string()),
                        inter_file_dependencies: true,
                        workspace_diagnostics: false,
                        work_done_progress_options: WorkDoneProgressOptions {
                            work_done_progress: Some(true),
                        },
                    },
                )),
                ..Default::default()
            },
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        self.client
            .log_message(MessageType::INFO, "crush-lsp initialized")
            .await;
    }

    async fn shutdown(&self) -> LspResult<()> {
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let uri = params.text_document.uri;
        let content = params.text_document.text;
        self.documents
            .write()
            .await
            .insert(uri.clone(), content.clone());
        let diagnostics = self.real_diagnostics(&content);
        self.client
            .publish_diagnostics(uri, diagnostics, None)
            .await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri;
        let content = params.content_changes[0].text.clone();
        self.documents
            .write()
            .await
            .insert(uri.clone(), content.clone());
        let diagnostics = self.real_diagnostics(&content);
        self.client
            .publish_diagnostics(uri, diagnostics, None)
            .await;
    }

    async fn completion(&self, params: CompletionParams) -> LspResult<Option<CompletionResponse>> {
        let uri = params.text_document_position.text_document.uri;
        let position = params.text_document_position.position;

        let documents = self.documents.read().await;
        let Some(content) = documents.get(&uri) else {
            return Ok(None);
        };

        let items = assist::completions(content, position);
        Ok(Some(CompletionResponse::Array(items)))
    }

    async fn signature_help(
        &self,
        params: SignatureHelpParams,
    ) -> LspResult<Option<SignatureHelp>> {
        let uri = params.text_document_position_params.text_document.uri;
        let position = params.text_document_position_params.position;
        let documents = self.documents.read().await;
        Ok(documents
            .get(&uri)
            .and_then(|content| signature::signature_help(content, position)))
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> LspResult<Option<GotoDefinitionResponse>> {
        let uri = params.text_document_position_params.text_document.uri;
        let position = params.text_document_position_params.position;
        let documents = self.documents.read().await;
        Ok(documents
            .get(&uri)
            .and_then(|content| assist::definition(content, position))
            .map(|range| GotoDefinitionResponse::Scalar(Location { uri, range })))
    }

    async fn hover(&self, params: HoverParams) -> LspResult<Option<Hover>> {
        let uri = params.text_document_position_params.text_document.uri;
        let position = params.text_document_position_params.position;

        let documents = self.documents.read().await;
        let Some(content) = documents.get(&uri) else {
            return Ok(None);
        };
        let known = assist::hover(content, position);
        let line = content
            .lines()
            .nth(position.line as usize)
            .unwrap_or("")
            .to_string();
        drop(documents);

        if let Some(value) = known {
            return Ok(Some(Hover {
                contents: HoverContents::Markup(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value,
                }),
                range: None,
            }));
        }
        // A local model is asked only when the user opted in: every hover
        // would otherwise send the line to it and wait for an answer.
        if line.trim().is_empty() || std::env::var("CRUSH_LSP_LLM_HOVER").as_deref() != Ok("1") {
            return Ok(None);
        }

        match self.llm.explain(&line, position.line + 1).await {
            Ok(explanation) => Ok(Some(Hover {
                contents: HoverContents::Markup(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value: explanation,
                }),
                range: None,
            })),
            Err(e) => {
                self.client
                    .log_message(
                        MessageType::WARNING,
                        format!("crush-lsp: hover LLM call failed: {e}"),
                    )
                    .await;
                Ok(None)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crush_frontend::diagnostics::DiagnosticSeverity as Fe;

    #[test]
    fn severities_map_to_editor_levels() {
        assert_eq!(severity_of(&Fe::Error), DiagnosticSeverity::ERROR);
        assert_eq!(severity_of(&Fe::Warning), DiagnosticSeverity::WARNING);
        assert_eq!(severity_of(&Fe::Note), DiagnosticSeverity::INFORMATION);
    }

    #[test]
    fn a_syntax_error_is_one_error_diagnostic() {
        let d = diagnostics_for("fn main( {");
        assert_eq!(d.len(), 1);
        assert_eq!(d[0].severity, Some(DiagnosticSeverity::ERROR));
        assert!(!d[0].message.is_empty());
    }

    #[test]
    fn clean_source_has_no_errors() {
        let d = diagnostics_for("2 + 3\n");
        assert!(
            d.iter()
                .all(|d| d.severity != Some(DiagnosticSeverity::ERROR)),
            "{d:?}"
        );
    }
}
