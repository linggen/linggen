#!/usr/bin/env bash
# The task rules block in a person's global agent rules file — the one writer.
#
#   rules-block.sh ensure <file>   the block's text on stdin; written into <file>
#                                  (appended, or put in place of the old one) when
#                                  it differs. Exit 0 = changed, 10 = already so.
#   rules-block.sh remove <file>   the block taken out; every other byte of the file
#                                  stays as it was. Exit 0 = changed, 10 = none there.
#   rules-block.sh show <file>     print the block the file holds (nothing if none).
#
# The text comes from Linggen (`ling_mem::reminders::RULES_BLOCK`, carried by the
# `session_start` answer as `rules_block`); it is never kept in the plugin. The
# block is found by its first and last lines, BEGIN and END below — a repo check
# holds them to the engine's `RULES_BEGIN` / `RULES_END`. Callers: autostart.sh
# (each session start, for its own host's file), config.sh --remove-rules, and
# antigravity.sh (carrying the block across a restage).
#
# Appending adds a newline, the block and a newline at the end of the file, so
# removing it gives back the same bytes. A change keeps one backup beside the file
# (<file>.linggen-bak) and lands by an atomic rename in the file's own folder; a
# symlinked file is written through its link. A file with a BEGIN line and no END
# after it, or with two blocks, is left untouched (exit 1).

set -u

BEGIN='<!-- BEGIN linggen task rules: the Linggen plugin keeps this block; an edit here is replaced -->'
END='<!-- END linggen task rules -->'

die() { printf 'rules-block: %s\n' "$*" >&2; exit 1; }
command -v perl >/dev/null 2>&1 || die "perl is required"

cmd="${1:-}"
file="${2:-}"
[ -n "$file" ] || die "usage: rules-block.sh ensure|remove|show <file>"
case "$cmd" in ensure|remove|show) ;; *) die "unknown command '$cmd' (ensure | remove | show)" ;; esac

block=""
if [ "$cmd" = ensure ]; then
  block="$(cat)"
fi

BEGIN="$BEGIN" END="$END" BLOCK="$block" exec perl -e '
  use strict; use warnings;
  my ($cmd, $file) = @ARGV;
  my ($B, $E, $new) = @ENV{qw(BEGIN END BLOCK)};
  sub fail { print STDERR "rules-block: $_[0]\n"; exit 1 }

  # Write through a symlink: the file it names is the one that changes.
  my $path = $file;
  for (1 .. 40) {
    last unless -l $path;
    my $to = readlink($path) // fail("cannot read the link $path");
    if ($to !~ m{^/}) { (my $dir = $path) =~ s{[^/]*$}{}; $to = $dir . $to; }
    $path = $to;
  }
  fail("$file: too many links") if -l $path;

  my $text = "";
  if (-e $path) {
    open(my $in, "<:raw", $path) or fail("cannot read $path");
    local $/; $text = <$in> // ""; close $in;
  }

  # The block in $text: [start, end) of BEGIN..END, BEGIN at a line start.
  my @at;
  my $from = 0;
  while ((my $i = index($text, $B, $from)) >= 0) {
    push @at, $i if $i == 0 || substr($text, $i - 1, 1) eq "\n";
    $from = $i + 1;
  }
  fail("$file holds the block twice; left as it is") if @at > 1;
  my ($start, $end);
  if (@at) {
    $start = $at[0];
    my $e = index($text, $E, $start);
    fail("$file has the block start with no end; left as it is") if $e < 0;
    $end = $e + length($E);
  }

  if ($cmd eq "show") {
    print substr($text, $start, $end - $start), "\n" if defined $start;
    exit 0;
  }

  my $out;
  if ($cmd eq "ensure") {
    $new =~ s/\n+\z//;
    fail("the text on stdin is not a marked block")
      unless index($new, "$B\n") == 0 && substr($new, -length($E)) eq $E;
    if (defined $start) {
      exit 10 if substr($text, $start, $end - $start) eq $new;
      $out = substr($text, 0, $start) . $new . substr($text, $end);
    } else {
      $out = $text . "\n" . $new . "\n";
    }
  } else {
    exit 10 unless defined $start;
    $end++ if substr($text, $end, 1) eq "\n";
    my $before = substr($text, 0, $start);
    # At the end of the file, the newline put before the block goes with it.
    $before =~ s/\n\z// if $end == length($text);
    $out = $before . substr($text, $end);
  }

  (my $dir = $path) =~ s{[^/]*$}{};
  $dir = "./" if $dir eq "";
  if (!-d $dir) {
    system("mkdir", "-p", $dir) == 0 or fail("cannot create $dir");
  }
  # The backup and the new file carry the mode of the file from their first
  # byte (a private 600 CLAUDE.md never has a 644 copy beside it).
  my $mode = -e $path ? (stat($path))[2] & 07777 : 0644;
  use Fcntl qw(O_WRONLY O_CREAT O_EXCL);
  sub write_new {
    my ($to, $bytes, $mode) = @_;
    unlink $to;
    sysopen(my $fh, $to, O_WRONLY | O_CREAT | O_EXCL, $mode & 0600) or return 0;
    binmode $fh;
    print $fh $bytes or return 0;
    close $fh or return 0;
    chmod $mode, $to;
    return 1;
  }
  if (-e $path) {
    write_new("$path.linggen-bak", $text, $mode) or fail("cannot back up $path");
  }
  my $tmp = "$path.linggen-tmp.$$";
  write_new($tmp, $out, $mode) or do { unlink $tmp; fail("cannot write $tmp") };
  rename($tmp, $path) or do { unlink $tmp; fail("cannot replace $path") };
  exit 0;
' "$cmd" "$file"
