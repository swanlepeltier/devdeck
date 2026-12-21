# Security model

DevDeck is a single-user local administration tool, not a multi-tenant service. Treat its session as shell access. Run as a non-root account on a trusted host. Keep the configuration directory private. Only register folders you control. Do not send credentials, private diffs or logs in issues.

The server binds IPv4 loopback. The API and WebSocket require the exact host and origin and a random token regenerated at startup. The UI keeps the token in memory, not a URL or browser store. No cross-origin API access. Embedded scripts only, no framing. Inline style is needed by the graph and terminal. Responses are not cacheable. Use a dedicated browser profile without extensions: extensions can read the DOM, including revealed secrets.

Use SSH forwarding over your private network, restrict SSH access, do not use Funnel, and do not place a proxy in front of the service. A forwarded connection has local privileges. Docker uses host networking on Linux: child processes can reach host services and can expose their own ports. Bind development apps to 127.0.0.1 and check their configuration. Never mount the Docker socket, your entire home, or host SSH keys.

Trust the local filesystem, Git configuration, installed tools and OS user. The application is not designed to defend against another process with the same user privileges actively swapping files, reading process memory, modifying Git configuration or intercepting the browser. Untrusted repository contents are not permission to execute code.
