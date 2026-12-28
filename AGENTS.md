# Running checks in parallel worktrees

Other worktrees may be building Heronite for hours. Start independent checks
directly. Avoid waiting for every `cargo` or `rustc` process on the machine to
exit. Cargo coordinates access to its build directory, and checks such as
`cargo fmt` can finish while a build runs.

When a step needs a previous command's result, wait on that tool session or
the specific child process (`wait "$pid"` in the shell that started it).
Check its exit status. A fixed sleep or a process-name search can miss a
failure or spend the whole timeout waiting on another worktree.

Keep the machine's configured job limits and compiler wrapper in place.
Run heavy checks that share a target directory in sequence. See
[CONTRIBUTING.md](CONTRIBUTING.md) for the full checks.
