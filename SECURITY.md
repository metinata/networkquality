# Security policy

## Supported versions

Security fixes are released for the latest version only.

## Reporting a vulnerability

Please do not report security vulnerabilities in public issues.

Report them privately through GitHub instead: open the repository's **Security**
tab and choose **Report a vulnerability**
([direct link](https://github.com/metinata/networkquality/security/advisories/new)).

Please include what you found, the steps to reproduce it, and the impact you expect.
You will get a reply as soon as possible and will be kept informed while a fix is
prepared. The published advisory will credit you, unless you prefer otherwise.

Examples of security issues in networkquality:

- accepting a server whose certificate does not verify, when `-k` was not given
- a test server or a configuration (`-C`) that can make networkquality read or
  write files other than its history, or run programs
- fetching a UPnP description from any computer other than the router
- results or history that contain what the README says they do not, such as a MAC
  address or your public IP address
- the test server (`-S`) answering with anything other than test data, or reading
  or writing files
