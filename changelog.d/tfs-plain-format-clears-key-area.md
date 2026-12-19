### TFS: an unencrypted format clears old key areas
- Installing unencrypted over an earlier encrypted install failed at step 3/5 ("the new TFS pool
  does not open"): the old pool's key area survived the format, so the new pool read as encrypted
  and refused to mount. `Pool::create_with` now zeroes both key areas when the pool is not
  encrypted (an encrypted pool's own key area is written before it and kept). Regression tests:
  `sealed_fs::unencrypted_pool_over_an_encrypted_one_mounts_and_leaves_no_key_area` and the QEMU
  case `install-plain`, whose disk now holds an old key area.
