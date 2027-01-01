# Runs a program on the machine a connection reaches and carries its sockets
# over this script's own input and output (see remote.rs), where there's no
# python3 for mux.py. Arguments: a directory, the names of the sockets to
# listen on in it, separated by commas, then the program and its arguments.
use strict;
use warnings;
use IO::Handle;
use IO::Select;
use IO::Socket::UNIX;
use POSIX qw(setsid WNOHANG);

my ($d, $names, @command) = @ARGV;
my $HIGH = 4 << 20;

sub frame {
    my ($kind, $channel, $data) = @_;
    $data = '' unless defined $data;
    return pack('a N N', $kind, $channel, length $data) . $data;
}

my %listeners;
my $index = 0;
for my $name (split /,/, $names) {
    my $listener = IO::Socket::UNIX->new(Type => SOCK_STREAM, Local => "$d/$name", Listen => 16)
        or die "insulr: $d/$name: $!\n";
    $listener->blocking(0);
    $listeners{fileno $listener} = [$listener, $index++];
}

pipe(my $out_r, my $out_w) or die "insulr: $!\n";
pipe(my $err_r, my $err_w) or die "insulr: $!\n";
my $pid = fork();
die "insulr: $!\n" unless defined $pid;
if ($pid == 0) {
    setsid();
    open(STDIN, '<', '/dev/null');
    open(STDOUT, '>&', $out_w);
    open(STDERR, '>&', $err_w);
    close $_ for $out_r, $out_w, $err_r, $err_w, map { $_->[0] } values %listeners;
    { exec { $command[0] } @command; }
    POSIX::_exit(127);
}
close $out_w;
close $err_w;
my %pipes = (fileno($out_r) => [$out_r, 'o'], fileno($err_r) => [$err_r, 'e']);
binmode STDIN;
binmode STDOUT;
syswrite(STDOUT, "insulr:mux\n");
STDIN->blocking(0);
STDOUT->blocking(0);

my ($out, $taken) = ('', '');
my (%channels, %ends);
my $last = 0;
my ($status, $drained, $stopping);
# A connection couldn't be accepted, as when no more files can be opened. It
# waits, so the listeners are left out of the next select, which would return
# for it at once.
my $resting = 0;

sub end_all {
    kill $_[0], -$pid;
}

sub stop {
    return if defined $stopping;
    $stopping = time;
    end_all('TERM');
}

sub close_channel {
    my ($channel, $tell) = @_;
    my $gone = delete $channels{$channel};
    delete $ends{fileno $gone->[0]};
    close $gone->[0];
    $out .= frame('C', $channel) if $tell;
}

sub again {
    return $!{EAGAIN} || $!{EWOULDBLOCK} || $!{EINTR};
}

$SIG{TERM} = $SIG{HUP} = $SIG{INT} = \&stop;
$SIG{PIPE} = 'IGNORE';

while (1) {
    if (!defined $status && waitpid($pid, WNOHANG) == $pid) {
        $status = ($? & 127) ? 128 + ($? & 127) : $? >> 8;
        $drained = time + 1;
    }
    last if defined $status && (!%pipes || time > $drained);
    end_all('KILL') if defined $stopping && time - $stopping > 3;
    my $full = grep { length($_->[1]) > $HIGH } values %channels;
    my ($reads, $writes) = (IO::Select->new, IO::Select->new);
    $reads->add(\*STDIN) unless defined $stopping || $full;
    if (length($out) < $HIGH) {
        $reads->add($_->[0]) for values %pipes, values %channels;
        $reads->add($_->[0]) for $resting ? () : values %listeners;
    }
    $resting = 0;
    $writes->add(\*STDOUT) if length $out;
    for (values %channels) {
        $writes->add($_->[0]) if length $_->[1];
    }
    my ($readable, $writable) = IO::Select::select($reads, $writes, undef, 0.2);
    for my $fh (@{ $readable || [] }) {
        my $fd = fileno $fh;
        next unless defined $fd;
        if ($fd == 0) {
            my $n = sysread(STDIN, my $data, 65536);
            if (!defined $n) {
                stop() unless again();
                next;
            }
            if ($n == 0) {
                stop();
                next;
            }
            $taken .= $data;
            while (length($taken) >= 9) {
                my ($kind, $channel, $size) = unpack('a N N', $taken);
                last if length($taken) < 9 + $size;
                my $sent = substr($taken, 9, $size);
                substr($taken, 0, 9 + $size) = '';
                next unless $channels{$channel};
                if ($kind eq 'D') {
                    $channels{$channel}[1] .= $sent;
                } elsif ($kind eq 'C') {
                    close_channel($channel, 0);
                }
            }
        } elsif (exists $listeners{$fd}) {
            my ($listener, $which) = @{ $listeners{$fd} };
            my $sock = $listener->accept;
            if (!$sock) {
                $resting = 1;
                next;
            }
            $sock->blocking(0);
            $last++;
            $channels{$last} = [$sock, ''];
            $ends{fileno $sock} = $last;
            $out .= frame('O', $last, chr $which);
        } elsif (exists $pipes{$fd}) {
            my $n = sysread($fh, my $data, 65536);
            if ($n) {
                $out .= frame($pipes{$fd}[1], 0, $data);
            } elsif (defined $n || !again()) {
                close $fh;
                delete $pipes{$fd};
            }
        } elsif (exists $ends{$fd}) {
            my $channel = $ends{$fd};
            my $n = sysread($fh, my $data, 65536);
            if ($n) {
                $out .= frame('D', $channel, $data);
            } elsif (defined $n || !again()) {
                close_channel($channel, 1);
            }
        }
    }
    for my $fh (@{ $writable || [] }) {
        my $fd = fileno $fh;
        next unless defined $fd;
        if ($fd == 1) {
            my $n = syswrite(STDOUT, $out, 65536);
            if (defined $n) {
                substr($out, 0, $n) = '';
            } elsif (!again()) {
                stop();
                $out = '';
            }
        } elsif (exists $ends{$fd}) {
            my $waiting = $channels{ $ends{$fd} };
            next unless length $waiting->[1];
            my $n = syswrite($fh, $waiting->[1], 65536);
            if (defined $n) {
                substr($waiting->[1], 0, $n) = '';
            } elsif (!again()) {
                close_channel($ends{$fd}, 1);
            }
        }
    }
}

$out .= frame('X', 0, pack('N', $status));
STDOUT->blocking(1);
while (length $out) {
    my $n = syswrite(STDOUT, $out, 65536);
    last unless defined $n;
    substr($out, 0, $n) = '';
}
end_all('TERM');
system('rm', '-rf', $d);
exit $status;
