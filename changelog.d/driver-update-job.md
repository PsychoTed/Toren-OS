### Driver VM: new versions of Linux and firmware find their own way

- A weekly job on GitHub (`driver-update.yml`) looks for a newer Linux of our long-term line and newer firmware from Ubuntu, builds the guests and the driver
  package with them, and opens a pull request with the versions, checksums and lists of devices. Nobody writes those by hand any more. A person still looks
  at it and merges it, and releases that exist are never removed (ADR-0071, section 3).
