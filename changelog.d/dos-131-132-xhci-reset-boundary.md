### xHCI reset completion near the discovery deadline

- Honor reset completion flags from PORTSC reads even if the matching
  Port Status Change interrupt has yet to be processed (DOS-131).
- Log ports deferred because their reset recovery time extends beyond
  the discovery window (DOS-132).
