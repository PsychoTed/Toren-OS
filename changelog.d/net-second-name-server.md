### Fixed
- Name lookups ask the next name server after two seconds without an answer. Before, only the first one of a network was ever asked. The log and `ping` now say when no name server answers.
