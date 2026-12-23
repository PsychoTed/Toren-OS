### Linux programs: no more waiting for something that already happened

- A program in `accept`, or in `read` or `write` of an `eventfd`, could sleep forever when another program
  connected or changed the value at just the wrong moment. The library looked first, and read the count
  of changes afterwards, so that it waited for the change after the one it had missed. Now it looks at
  the state that comes with the count.
