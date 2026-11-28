# Development requirements

Implement new Rust code; existing private projects are behavior references only. Do not copy their source or history. Repository publication and pushes require user authorization; the initial public repository and v0.1.0 release were authorized on 2026-11-24. Never store test-host credentials or private captures here.

Run formatting, all-target Clippy with warnings denied, the four configured complexity lints, relevant tests, release builds, and applicable security/license checks locally before pushing. Use the same rules in CI. Do not suppress complexity failures or increase thresholds to pass.

No deployment assets. The product is one executable. Releases need a new explicit release request. Remote testing belongs only under /home/wifi-service/wifi-suite and its subdirectories.

Ship and deploy direct executables, with remote runtime dependencies kept under the same home directory. Do not add deployment container assets or publish images without explicit user authorization.

# Linux development environment

- On Windows, prefer WSL Containers (`wslc.exe`) for local Linux builds, tests, and isolated Linux tooling. Use this in place of a long-lived WSL distribution or Docker Desktop for these tasks.
- Use native Windows tooling for Windows builds and tests. Keep hardware-dependent validation on a supported target host when the required GPU or runtime is unavailable in local containers.
- If `wslc` is unavailable, fall back to an existing WSL distribution and mention the fallback. Also allow a fallback when explicitly requested or when a concrete `wslc` limitation prevents the task; explain the limitation.
- This preference covers local development and testing. It does not authorize publishing container images or changing deployment or release workflows.
