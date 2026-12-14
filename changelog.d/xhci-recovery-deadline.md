### xHCI recovery deadlines

- Share a 150 ms deadline across interrupt endpoint recovery and any slot
  retirement triggered by that attempt (DOS-149).
- Abort timed-out commands and restart on a separate command-ring segment
  after the controller confirms the stop. Ignore unmatched and abort
  completion events during later commands (DOS-150).
