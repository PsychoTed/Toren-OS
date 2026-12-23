### Fixed
- Name lookups ask the next name server after two seconds without an answer, or at once when one says that it cannot
  answer. Before, only the first one of a network was ever asked. After five minutes the first one gets a new chance.
  The log and `ping` now say when no name server answers.
