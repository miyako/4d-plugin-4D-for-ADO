DBGateway for Windows
=====================

Contents
--------
  dbgateway.exe            the gateway service (signed)
  dbgateway.toml.example   configuration reference with every key and default
  install-service.ps1      installs and starts the service
  uninstall-service.ps1    stops and removes the service
  README.txt               this file
  SHA256SUMS               digests of the files above
  PACKAGE.json             version, commit and signing provenance

The gateway is the Windows side of DBGateway: the 4D plugin talks to it over a
local socket instead of calling ADO / OLE DB in the 4D process, so 4D can use
any ODBC or OLE DB provider, 32-bit or 64-bit.

Install
-------
1. Unzip somewhere temporary and right-click PowerShell -> "Run as
   Administrator".
2. Change to this folder and run:

     .\install-service.ps1

   Without arguments the script generates a configuration with a random
   client token in %ProgramData%\DBGateway\dbgateway.toml, prints the token,
   registers the service and starts it.
3. Copy the printed token into the 4D database (see the user guide) - it is
   not stored anywhere in recoverable form.

To use your own configuration instead, pass it:

     .\install-service.ps1 -Config C:\ProgramData\DBGateway\dbgateway.toml

Service control
---------------
     .\dbgateway.exe service query
     .\dbgateway.exe service start
     .\dbgateway.exe service stop
     .\dbgateway.exe service uninstall

or the usual Get-Service / Start-Service / Stop-Service commands.

Logs and troubleshooting
------------------------
The service writes JSON lines to %ProgramData%\DBGateway\dbgateway.log (set
[log] file in the configuration). "dbgateway.exe check-config --config <file>"
validates a configuration without starting anything, and the event log records
start failures. See docs/troubleshooting.md in the repository.

Upgrade
-------
Run uninstall-service.ps1, replace dbgateway.exe in this folder (the
configuration in %ProgramData%\DBGateway is kept), then run
install-service.ps1 again. install-service.ps1 keeps an existing
configuration, so the client token stays valid.

If you installed with the setup program, run the new version's setup over it:
the setup stops the service, replaces the files and registers the service
again.

Uninstall
---------
     .\uninstall-service.ps1

Add -RemoveData to delete the configuration and logs as well.

Security
--------
The default configuration listens on 127.0.0.1 only, with token
authentication. Remote clients require [tls] and auth.mode = "token"; the
gateway refuses to start with a non-loopback address otherwise. The service
account defaults to LocalSystem; use -Account with a low-privilege account to
run it with fewer rights.
