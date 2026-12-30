# Contributing

Thanks for your interest in LV Music LED!

- Bug reports: include your board, LED type/count, firmware version
  (serial boot banner) and the serial log around the problem.
- Pull requests: keep changes small and focused. Run
  `cargo test --release` in the repository root and make sure
  `cargo build --release` succeeds in `firmware/` before submitting.
- The ESP32-C3 is a small chip: avoid adding background work or
  per-frame allocations; 60 fps with the WiFi panel must stay smooth.
- By contributing, you agree your contribution is licensed under the
  MIT License (see `LICENSE`).
