# Security policy

## Reporting vulnerabilities

Please **do not** open public GitHub issues for security problems.

Email maintainers via the contact method listed on the project’s GitHub organization or primary maintainer profile, with:

- Description and impact
- Steps to reproduce
- Affected versions/commits if known

We aim to acknowledge within a few business days. We will coordinate disclosure once a fix is available.

## Threat model (honest scope)

Freefall is a **local computer-use agent**: it can click, type, open apps, and follow URLs you instruct it to. Treat it like handing someone your keyboard.

**In scope for design:**

- Code-enforced approval for classified risky actions (see [docs/safety.md](docs/safety.md))
- API keys in OS keychain, not plain config
- No built-in telemetry
- Screen content described to the model as untrusted data
- URL scheme restriction (`http`, `https`, `mailto` only)
- App launch without shell interpolation

**Out of scope / user responsibility:**

- A malicious or compromised model endpoint (including a hijacked local proxy)
- Approving a risky action you did not read
- Prompt injection via on-screen text (the model may be tricked; approvals exist to limit blast radius)
- Unsigned third-party builds
- Bypassing OS permission prompts by running with elevated privileges

## Dependencies

We track Rust and npm advisories via CI and routine updates. Report supply-chain concerns with the same private channel.

## Hardening tips for users

- Prefer local models on `127.0.0.1` for sensitive workflows.
- Turn on confirmation for all actions when trying a new model or provider.
- Clear the local action log on shared machines.
- Install only releases or builds you built yourself.