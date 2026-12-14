### Intel USB port return checks

- Disable SuperSpeed terminations before routing shared USB 2 ports back
  to EHCI, matching Linux shutdown order (DOS-125).
- Require an interrupt-enabled scheduler context for xHCI shutdown. Test
  port-return completion, retirement failures and the power-off wait
  deadline (DOS-126).
