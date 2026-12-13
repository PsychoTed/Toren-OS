### xHCI activation and retirement follow-up

- Budget temporary alias contention per register access so time spent waiting
  for reset does not consume the alias acquisition budget (DOS-108).
- Test activation with a read-only grant, No Snoop enabled and refused or
  unreadable Command readback. Document quarantine on uncertain activation
  (DOS-109).
