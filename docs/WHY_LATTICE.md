[![English](https://img.shields.io/badge/English-Active-2563eb?style=flat-square)](./WHY_LATTICE.md) [![한국어](https://img.shields.io/badge/한국어-Korean-475569?style=flat-square)](./ko/WHY_LATTICE.md)

# Why Lattice AI Exists

Current release: **15.9.0 — Lean 28-Crate Core & Native Engine**.

**Lattice AI is a local-first Digital Brain that keeps your knowledge durable
across any AI model.**

AI models change quickly. A model you use today may be replaced tomorrow, and a
cloud chat history can become scattered across tools. Lattice AI exists so the
durable asset is not the model. The durable asset is your Brain.

## The Problem

Most AI products start with a model and treat your context as temporary prompt
material. That breaks down for real work:

- project decisions disappear into old chats;
- documents and notes stay disconnected from conversations;
- switching models often means losing useful context;
- graph tools expose implementation detail before user value;
- cloud-only products make your knowledge hard to inspect, back up, or move.

## The Lattice Answer

Lattice AI keeps conversations, documents, memories, decisions, relationships,
and source provenance in a private local Brain. Models can be local, or an
optional cloud worker you hire (OAuth CLI or an API key). Default is local.
The Brain remains.

The graph matters as visible proof, but a graph editor is not the product
identity. The product identity is a local-first Digital Brain: the user talks or
adds a source, watches it enter memory, sees the real relationships that emerge,
and uses those memories to drive reviewed automation.

The current main-branch experience is intentionally not a dashboard. The first
screen leads with a living knowledge journey around the conversation composer:
chat, file, folder, note, and web inputs flow into the Brain; a bounded real
graph makes new connections visible; and grounded next actions explain which
memory and evidence they use. Evidence-backed Brain Brief, deeper memory rings,
and runtime detail remain available without turning the first screen into an
operator console. Primary navigation follows human tasks — Chat, Sources,
Memory, and Work — while models, workspace controls, and administration stay
secondary.

## Practical Reasons To Use It

- Ask what the team decided and see the source.
- Add documents and build a searchable private memory.
- Prepare from old notes, project decisions, and files.
- Preserve context when moving between models. Cloud is optional; default
  is local.
- Export or restore the Brain as an encrypted `.latticebrain` archive.
- Use Korean or English without changing the underlying Brain. Korean queries
  are read as Korean, particles and all, rather than as strings that happen to
  share a prefix.
- Avoid fake answers when no model or evidence is available.
- Run on the model your machine can actually hold. The loop measures what a
  model can produce and adapts to it — a model too small to emit a tool call is
  walked through numbered choices instead of being told it failed — with the
  same permission gates and safeguards on every path.

## What Lattice AI Is Not

- Not hosted SaaS by default.
- Not just a model launcher.
- Not just a graph viewer.
- Not a generic dashboard.
- Not a note-taking clone.
- Not a ChatGPT or Claude clone.

Lattice AI is for people who want their knowledge to survive model changes.
