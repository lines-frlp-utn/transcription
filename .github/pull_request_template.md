## Por qué

## Qué cambia

## Cómo lo verifiqué

- [ ] `cargo fmt --check`
- [ ] `cargo clippy --locked --all-targets -- -D warnings`, con y sin `--no-default-features --features transcribe`
- [ ] `cargo test --locked`, con y sin `--no-default-features --features transcribe`
- [ ] Si cambia algo que el usuario ve, actualicé `CHANGELOG.md`
