### Shared Intel USB port lifecycle

- Warn on unverified Intel port routing and continue with the available
  xHCI ports (DOS-123).
- Return the switchable ports on Panther Point and Lynx Point LP to EHCI
  after verified controller retirement. The power-off path retires live
  affected controllers and waits for pending port returns (DOS-124).
