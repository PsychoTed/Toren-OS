### ADR-0024 (proposal): window decorations
- Server-side decorations by default: a thin focus border in tiling mode, a thin title bar with visible
  controls in floating mode. Client-side decorations only as a negotiated opt-in, with a soft corner rule
  that never clips content.
- A compositor-drawn trust border around the whole window that no client can cover, security zones shown
  with colour plus icon or text, and an indicator the client cannot cover when entering fullscreen.
