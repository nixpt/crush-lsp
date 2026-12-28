# crush-lsp

A Language Server Protocol implementation for [Crush](https://crushlang.org).

```bash
cargo install --path .
# then point your editor's LSP client at the `crush-lsp` binary (stdio transport)
```

## What actually works today

- **Real diagnostics.** Every edit is parsed through [`crush-frontend`](https://github.com/nixpt/crush-ast)
  — the actual Crush compiler frontend — and genuine parse/compiler errors are
  published as LSP diagnostics. Not a stub, not a mock: try opening a file with
  a syntax error and you'll get a real one back.
- **Completions.** From Crush itself, not a hand-written list:
  - after `fs.` (or any capability namespace): that namespace's capabilities,
    each with its arity, its effects and the `crush run` grant it needs;
  - elsewhere: the lexer's keywords, the capability namespaces, the bare
    built-ins (`len`, `push`, ...) and the functions, structs and variables
    the file defines.

  The capabilities come from `data/caps.json`, the output of
  `crush-run caps --json`. Refresh it with `scripts/update-caps.sh` when
  crush-ast adds or renames a capability.
- **Hover.** On a capability: its signature, grant and effects. On a
  namespace: how many capabilities it has and their grants. On a keyword, in
  any of the languages the lexer accepts (`let`, `manau`, `设`, `させ`): what it
  does. On a function the file defines: its parameters and its `@errors`,
  `@reads` and `@writes`.
- **Signature help.** Inside the arguments of a capability (`fs.read(`) or a
  function the file defines (`area(2, `): the signature, with the argument
  the cursor is on highlighted. Capabilities show `arg1`, `arg2`... since the
  catalog gives their arity, not their names. Works while the file does not
  parse. Strings, comments, lists and nested calls do not throw the count.
- **Go to definition.** On a name the file defines with `fn`, `struct` or
  `let` (keyword aliases too): jumps to it. A shadowed `let` goes to the
  nearest one above the cursor; a function called before its `fn` still
  resolves. Same file only.
- **Optional LLM hover.** With `CRUSH_LSP_LLM_HOVER=1`, a hover on anything
  else asks a local model via [pipefish](https://github.com/nixpt/seahorse)
  (`PIPEFISH_URL`, default `http://127.0.0.1:11450`; model `OLLAMA_MODEL`,
  default `llama3.2-1b.Q8_0`) to explain the line. It is off by default: it
  sends the line to the model on every hover and waits for the answer.

## Where this came from

Ported from `exosphere/crates/ai/services/lsp` ("AI Native LSP Server"), which
had real `tower-lsp` protocol scaffolding and a hand-written completion dictionary
(replaced here by the capability catalog, which it did not match),
but its "AI/ecosystem integration" layer — `JokerAssistantClient`, `CSSClient`,
`CESClient`, `CDSClient` — was entirely stubbed. Every method on those either
returned `Ok(vec![])` or a hardcoded placeholder string like `"AI-powered
hover information"`. None of it was deleted by mistake or regressed; it was
never real. This project keeps what worked (the protocol layer, a genuinely-functional `LlmClient` that was sitting unused
alongside the stubs) and replaces the fake integrations with things that
actually do something:

| Original (exosphere lsp-capsule) | Here |
|---|---|
| `JokerAssistantClient` (stub, `Ok(vec![])`) | deleted |
| `CSSClient::analyze_code` (stub, `Ok(vec![])`) | `crush-frontend::check_source` — real parser |
| `CESClient` / `CDSClient` (stubs, no methods) | deleted |
| `get_hover_info` (hardcoded string) | catalog, keyword and signature hover; `LlmClient::explain` behind `CRUSH_LSP_LLM_HOVER=1` |
| `joker.rs`'s `JokerClient` (real, but unused) | not ported yet — see below |

## Not done yet

- Go to definition doesn't know function parameters or other files, and its
  scan, like completion's, reads `fn`/`let` inside a string as a definition.

- Commas between a lambda's own parameters (`|a, b|`) inside a call's
  arguments are counted as argument separators by signature help.

- **Code actions.** The original had a `// TODO: Fix AI code actions
  integration` that returned `None` unconditionally; this port also returns
  `None` — honestly, rather than re-adding the TODO. A real version (offer a
  fix via `LlmClient::fix_suggestion` for each diagnostic) is a natural next
  step, needs `execute_command` wired up.
- **`joker.rs`'s `JokerClient`** (routes through Joker MCP's model-routing
  layer rather than hitting pipefish directly) was real and working in the
  original but isn't ported here — `pipefish` alone is simpler and doesn't
  need joker-mcp reachable at LSP runtime. Worth revisiting if multi-provider
  routing matters more than simplicity.
- Structured per-error diagnostic locations on parse *failure* (as opposed to
  successful-parse warnings, which already have real line/col). `check_source`
  only exposes parse failures as a single joined error string; a real fix
  needs `crush-frontend`'s parser to expose structured spans on failure, not
  just success.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache License 2.0](LICENSE-APACHE), at your option.
