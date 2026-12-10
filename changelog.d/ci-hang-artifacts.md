### CI: register dumps saved as artifacts
- The `test-logs` artifact now also holds `build/test/*.hang`, the per-CPU register dumps that
  `tests/run.sh` writes when a case times out (DOS-035). Before, only `*.log` was uploaded.
