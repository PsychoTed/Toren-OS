# Several Linux programs at once, for tests/linux_programs.py: BusyBox runs this on Toren and on Linux, and
# both must print the same. The programs are in the folder `bin`, and it starts in the folder above that.
exec 2>&1
mkdir work
cd work

printf 'roses are red\nviolets are blue\n' > poem
printf '#!/usr/bin/busybox sh\necho "$# arguments: $*"\nexit 3\n' > script
chmod 755 script

echo '-- pipes'
cat poem | tr a-z A-Z | sort -r
seq 1 2000 | sort -n | head -n 3
seq 1 20000 | wc
yes | head -n 2
lines=$(cat poem | wc -l); echo "lines: $lines"
seq 5 | while read n; do echo "<$n>"; done
seq 9 | xargs -n 3 echo row
# Writes often enough to get memory for the pipe (ADR-0069), is quiet while the reader sleeps, and ends.
(i=0; while [ $i -lt 90 ]; do echo $i; i=$((i + 1)); done; while [ $i -lt 9000 ]; do i=$((i + 1)); done) | cat | wc

echo '-- open files'
echo one > shared; (echo two; sh -c 'echo three'; echo four) >> shared; cat < shared
(read line; echo "first: $line"; sh -c 'read line; echo "second: $line"') < poem
exec 3> three; echo via three >&3; sh -c 'echo and again >&3'; exec 3>&-; cat three
cat poem | tee copy | wc -c; cat copy

echo '-- how programs end'
sh -c 'exit 7'; echo $?
sh -c 'kill -9 $$'; echo $?
./script a 'b c'; echo $?
./missing; echo $?
sh -c 'kill -SEGV $$'; echo $?
timeout 1 sleep 100; echo $?
seq 100000 | head -n 1; echo $?

echo '-- in the background'
sleep 1 & echo started; wait; echo ended
(exit 3) & wait $!; echo $?
sleep 100 & p=$!; (sleep 1; kill $p) & wait $p; echo $?
sh -c 'trap "echo stop; exit 4" TERM; echo ready > flag; while :; do sleep 1; done' &
while [ ! -s flag ]; do sleep 1; done; kill $!; wait $!; echo $?
# Its loop makes no system calls.
sh -c 'echo ready > busy; while :; do :; done' &
while [ ! -s busy ]; do sleep 1; done; kill $!; wait $!; echo $?

echo '-- programs that see each other'
/usr/bin/busybox sleep 100 & p=$!
until grep -q sleep /proc/$p/cmdline; do :; done
tr '\0' ' ' < /proc/$p/cmdline; echo
cat /proc/$p/comm; readlink /proc/$p/exe
cut -d ' ' -f 2 /proc/$p/stat
grep PPid /proc/$p/status | tr '\t' ' ' | sed "s/$$/this shell/"
ps -o pid,args | grep "^ *$p " | sed "s/^ *$p/it/"
cd /proc/$p; ls -d stat exe fd | cat; cd - > /dev/null
[ $(ls /proc | grep -c "^$p\$") = 1 ] && echo listed
echo x > /proc/version; mkdir /proc/new
# Whether the shell also says "Terminated" depends on when the program ends, on Linux too.
{ kill $p; wait $p; } 2> /dev/null; echo $?; ls /proc/$p 2>&1 | wc -l

for program in processes pipes locks turns sockets timers names passing long watching packets asking stopping later greedy; do
    echo "-- $program"
    mkdir $program
    cd $program
    # What the first and the third of them expect (`linux/tests/programs.rs`).
    printf text > plain
    printf 'only text\n' > text
    : > empty
    printf '#!/no/such/file\n' > lost
    printf '#!itself\n' > itself
    printf '#! /usr/bin/busybox echo\n' > script
    chmod 755 text empty lost itself script
    head -c 100 /dev/zero | tr '\0' x > file
    if [ $program = watching ]; then
        mkdir folder other
        echo 1 > folder/one
        echo secret > secret
        chmod 200 secret
    fi
    ../../bin/linux-$program; echo "status $?"
    cd ..
done

# Not in `linux/tests/programs.rs`: there each program has pages of its own.
echo '-- one copy of what is read'
../bin/linux-later same

echo '-- a large file'
seq 60000 > big; md5sum big; dd if=big bs=300000 2>/dev/null | md5sum

echo '-- the room of a removed file comes back'
# Larger than what one transaction removes (TFS-029), though most of it is a hole. TFS gives blocks back some
# transactions later. On Linux others use the same disk, so there is nothing to compare.
room() { stat -f -c %f .; }
seq 600000 > gone; truncate -s 200M gone; sync; full=$(room)
rm gone; ls gone 2>&1
i=0; while [ "$(uname -v)" = '#1 Toren OS' ] && [ "$(room)" -lt $((full + 500)) ]; do
    [ $i = 200 ] && echo "still $(room) blocks, $full before" && break
    i=$((i + 1)); echo $i > tick; sync
done; echo done
