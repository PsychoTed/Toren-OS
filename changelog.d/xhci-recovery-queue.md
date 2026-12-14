### xHCI recovery queue isolation

- Start a recovery step's timeout when the operation is submitted. Keep
  queued recovery and retirement pending through command ring aborts
  without consuming their hardware time budgets (DOS-155).
- Test the successful recovery and endpoint drop state transitions
  (DOS-156).
- Accept the expected transfer stop notifications on the original
  interrupt TRB during endpoint recovery (DOS-157).
