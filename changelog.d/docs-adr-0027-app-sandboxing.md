### ADR-0027 (proposal): app sandboxing policy
- Every program, native or Linux, runs in its own box: manifest of requested capabilities, powerbox file
  picker, private TFS storage per program, network as a capability, revocable grants, capability-gated
  process enumeration, contained Linux view. Requirements only, nothing implemented yet.
- Side-channel limits and the Basic security tier stated honestly; usability of sharing between boxes
  left as an open question.
