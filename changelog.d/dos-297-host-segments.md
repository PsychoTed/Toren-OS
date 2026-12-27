### Security

- On Intel processors, the kernel loads its segment table's register again each time a virtual machine stops. The processor changes that register's limit, so that programs could reach past the end of the table (DOS-297). What a program left in the data segment registers no longer matters to a virtual machine that starts.
