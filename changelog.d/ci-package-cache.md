### CI: Ubuntu packages from a cache

- Pull requests install QEMU and the other Ubuntu packages from a cache that `main` renews every week,
  instead of downloading them in every job. A slow Ubuntu server could use up a job's whole time limit
  before the first test. Without a usable cache the job downloads as before.
