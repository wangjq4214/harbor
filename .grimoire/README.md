# Grimoire

Durable project terminology, non-obvious architectural decisions, and active acceptance contracts live here. Implemented behavior is maintained in code (`crates/`, `src/`) and documentation (`docs/`); completed specs and execution tickets are retired once their durable rationale and contracts survive in code, `docs/`, or retained ADRs.

## Navigation

- [Project terminology and domain relationships](./CONTEXT.md)
- [Terminal protocol terminology](./CONTEXT-terminal-protocol.md)
- [Architecture decisions](./adr/)
- [Requirements specifications](./spec/)

## Acceptance Baseline

The owner confirms that existing delivered specifications are implemented and accepted. Most historical specs have been retired to code and `docs/`; `.grimoire/spec/` retains only specs tracking explicit unresolved Windows desktop or remote acceptance obligations ([`0030-command-palette.md`](./spec/0030-command-palette.md), [`0056-pane-workspace.md`](./spec/0056-pane-workspace.md), [`0066-multi-pane-render-memory-optimization.md`](./spec/0066-multi-pane-render-memory-optimization.md), [`0076-osc7577-program-resume-protocol.md`](./spec/0076-osc7577-program-resume-protocol.md), and [`0081-drag-drop-file-paths-and-clipboard-image-injection.md`](./spec/0081-drag-drop-file-paths-and-clipboard-image-injection.md)).

## Lifecycle

- `CONTEXT*.md` records non-obvious project terminology and ownership boundaries.
- `adr/` preserves consequential architectural choices, security/operational constraints, and rejected alternatives.
- `spec/` retains only active contracts with outstanding acceptance obligations or unresolved requirements.
- `ticket/` is temporary execution planning and is removed after implementation and verification handoff.
