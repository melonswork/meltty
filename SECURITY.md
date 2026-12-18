# Security

A terminal reads untrusted input: whatever a program, a file or a remote
host prints reaches meltty's parser. A sequence of bytes that makes
meltty do something its user did not ask for is a security issue, for
example:

- running a command, or writing to a file or the clipboard beyond what
  its settings allow;
- sending back to the program data it should not get (a reply sequence
  that leaks the clipboard, a file or other panes' contents);
- reading files through an image protocol beyond what the protocol
  allows;
- crashing, hanging or using memory without bound.

## Reporting

Please report such issues privately, through GitHub's
[private vulnerability reporting](https://github.com/melonswork/meltty/security/advisories/new),
not in a public issue. Include the bytes or steps that trigger it, the
version (`meltty --version`) and the operating system.

meltty is a personal project, so there is no bounty and no fixed
response time, but reports are read and taken seriously. Fixes go to the
`main` branch; there are no maintained older versions.
