Do not modify root `README.md` unless asked. Deliver changes as Scope requests, not GitHub PRs.

Never add source comments. CI rejects them. Use clear names, and give the reason in your final message. Run `./dev/check guardrails` before pushing.

Make the smallest change that does what was asked. Inspect comparable code and its tests first, and reuse its patterns. If one falls short, explain why and fix it at the shared boundary. Verify what callers rely on, including repeated use and failure recovery.
