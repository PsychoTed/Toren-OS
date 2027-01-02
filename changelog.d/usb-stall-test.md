### A USB keyboard that refuses requests is tested

- The case `usb-stall-shell` has a keyboard that stalls `GET_PROTOCOL` in the data stage of the transfer, as some real keyboards do and none of QEMU's
  does. Toren's driver frees the endpoint, and the keyboard types (DOS-141, #529). No change to the driver was needed.
