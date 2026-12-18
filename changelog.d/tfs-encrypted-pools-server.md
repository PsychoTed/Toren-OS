### TFS encryption, step 1: the file service mounts encrypted pools

- TFS: `Pool::has_key_area` tells an encrypted pool from an unencrypted one without consuming the
  device, and `Tree::try_unlock` / `Fs::try_unlock` give the device back after a wrong secret or
  any other key area error, so a disk behind a one-client driver can be unlocked on a second try.
- `tfs-server` keeps an encrypted pool **locked** instead of mounting or replacing it: file
  requests fail with the new error 14 until a secret arrives on the optional `tfs-unlock` endpoint
  (protocol 3 ops `UNLOCK` and `POOL_STATE`, errors 14 to 17). The request buffer is wiped after
  each request. `Service::create_sealed` makes an encrypted pool (recovery key plus an optional
  password slot) for the installer; the `home` volume of such a pool is the system volume, so it
  can never be switched to unencrypted.
- Argon2id budget (TFS-025): the kernel passes `tfs-server` `argon2-kib=<KiB>` (half the RAM
  free at start, at most 1 GiB) and raises that process's page limit by as much; processes now
  carry their own page limit (default still 64 MiB, only the kernel raises it). The server's
  allocator maps allocations of 32 MiB or more separately and unmaps them on free, so Argon2id's
  memory is held only during an unlock. New self-test `argon2_budget` (73).
- Not yet reachable: the kernel hands out `tfs-unlock` with the unlock program (next step), and
  the installer still writes unencrypted test pools until the encrypted installer lands.
