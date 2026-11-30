# The member app

On every Claktory in an organization: what the organization set there
(who's in it, its pipes, providers, updates and what it shares), for the
people who use it. Read-only; only the organization's admins change
these, in the org app. Carrying it is what makes a Claktory a member.

A WebAssembly component of the `claktory:app@1.2` world `app-with-org`.
Claktory installs it when a Claktory joins its organization, and the
owner can open it but not stop, remove or hand it to an agent. It has
no tools. Its one view, `main`, reads the organization's documents as
the person it's drawn for, keeps none of them, and is drawn again
whenever one changes.

```sh
cargo test     # natively, against a stand-in host
./build.sh     # dist/member.clapp, signed with a development key (tier Local, so it can't ask for [org])
```
