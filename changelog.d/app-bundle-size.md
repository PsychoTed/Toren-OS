### An image with too many apps is not built

- `make iso LINUX_APPS=...` with more than 1 GiB of apps built an image whose installer put none of them on the disk and did not say so. Now the build
  stops and says how large the apps are.
