# Fair Launch V2 (X1 Mainnet)

This branch holds the V2 source of `fair_launch_program` that is deployed on X1 Mainnet.

| Item | Value |
|---|---|
| Program ID | `2NWX2Tn5ywkAEUiHxPm5Y28vQAghrDzHcMe78fv2NYye` |
| Deploy slot | 98109702 |
| sha256 of the built `target/deploy/fair_launch_program.so` | `c65ef76722da3d4ccfd716d3b3ef08a782087fbc76f58dca18d815850d0a3740` |
| Base commit | `3e5641d` (the previous version on `main`) |

The on-chain program data was read on 2026-12-12 and matches this sha256.

## Rebuild

Toolchain: Agave/Solana CLI 2.1.21, `cargo build-sbf` (platform-tools v1.43, rustc 1.79), using the committed `Cargo.lock`.

```
cargo build-sbf
sha256sum target/deploy/fair_launch_program.so
```

Older documents in this repository (README, verification notes, any committed `.so` file) describe the earlier version.
