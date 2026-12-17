### Review findings DOS-158

- xhci-driver: a Stopped / Stopped - Length Invalid event (codes 26/27) for any TRB of an
  interrupt endpoint's ring is tolerated and logged while our Stop Endpoint is outstanding, so a
  Stop on an idle endpoint, or racing a TD that just completed, no longer retires the slot. The
  outstanding-stop marker is cleared when the endpoint is rearmed or dropped (DOS-158).
