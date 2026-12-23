#!/usr/bin/env node
/**
 * OpenTAKServer container-side provisioning payload and CLI helper.
 *
 * OpenTAKServer itself runs inside its pinned Python/Flask Docker container.
 * This TypeScript module keeps the container provisioning snippet out of tracked
 * `.py` files while preserving identical localhost server cert + synthetic user
 * provisioning inside the isolated OTS container.
 */
import fs from "node:fs"
import { parseArgs } from "node:util"
import { isMainModule, printHelpAndExit, runCommandChecked } from "./lib.ts"

export const OTS_PROVISION_SCRIPT = `import json
import os
import secrets
import shutil
import sys
from pathlib import Path
from opentakserver.app import create_app
from opentakserver.certificate_authority import CertificateAuthority
from opentakserver.extensions import db, logger
from opentakserver.models.Group import Group
from opentakserver.models.GroupUser import GroupUser
from flask_security import hash_password

os.umask(0o077)
app = create_app(cli=True)
with app.app_context(), app.test_request_context(base_url="https://localhost"):
    ca = CertificateAuthority(logger, app)
    ca.issue_certificate("localhost", server=True)
    for suffix in ("pem", "nopass.key"):
        shutil.copyfile(f"/data/ca/certs/localhost/localhost.{suffix}", f"/data/ca/certs/opentakserver/opentakserver.{suffix}")
    credentials = {"p12_password": app.config["OTS_CA_PASSWORD"]}
    for name in ("rustytak-sender", "rustytak-recipient"):
        password = secrets.token_urlsafe(32)
        user = app.security.datastore.find_user(username=name)
        if user is None:
            user = app.security.datastore.create_user(username=name, password=hash_password(password), roles=["user"], active=True)
            db.session.commit()
        else:
            user.password = hash_password(password)
        credentials[name] = password
        ca.issue_certificate(name)
        group = db.session.query(Group).filter_by(name="__ANON__").one()
        for direction in (Group.IN, Group.OUT):
            if not db.session.query(GroupUser).filter_by(user_id=user.id, group_id=group.id, direction=direction).first():
                db.session.add(GroupUser(user_id=user.id, group_id=group.id, direction=direction, enabled=True))
    admin = app.security.datastore.find_user(username="administrator")
    if "--https" in sys.argv:
        # OTS's normal login form disallows hyphens in usernames. Keep the
        # existing certificate-only users and add a login-valid synthetic user.
        credentials["rustytak_https"] = secrets.token_urlsafe(32)
        app.security.datastore.create_user(username="rustytak_https",
            password=hash_password(credentials["rustytak_https"]), roles=["user"], active=True)
    credentials["administrator"] = secrets.token_urlsafe(32)
    admin.password = hash_password(credentials["administrator"])
    db.session.commit()
    Path("/data/credentials.json").write_text(json.dumps(credentials))
print("Provisioned localhost server certificate and two synthetic users with IN/OUT membership in __ANON__.")
`

export function writeProvisionScript(destinationPath: string): void {
  fs.writeFileSync(destinationPath, OTS_PROVISION_SCRIPT, { encoding: "utf8", mode: 0o600 })
}

export function provisionOtsContainer(options: {
  readonly project: string
  readonly composeFile: string
  readonly https?: boolean
}): string {
  const args = [
    "compose",
    "-p",
    options.project,
    "-f",
    options.composeFile,
    "exec",
    "-T",
    "web",
    "python",
    "-",
    ...(options.https ? ["--https"] : [])
  ]
  return runCommandChecked("docker", args, { input: OTS_PROVISION_SCRIPT })
}

const USAGE = `Usage: node tools/ts/reference/provision_ots.ts [options]

Provision localhost server certificate and synthetic users inside an isolated OTS container.

Options:
  --print             Print the container provisioning payload to stdout and exit
  --project <name>    Docker Compose project name
  --compose <path>    Path to compose.json
  --https             Also provision the login-valid rustytak_https user
  -h, --help          Show this help message
`

export function main(argv: readonly string[] = process.argv.slice(2)): number {
  const parsed = parseArgs({
    args: [...argv],
    options: {
      print: { type: "boolean", default: false },
      project: { type: "string" },
      compose: { type: "string" },
      https: { type: "boolean", default: false },
      help: { type: "boolean", short: "h", default: false }
    },
    allowPositionals: false
  })
  if (parsed.values.help) {
    return printHelpAndExit(USAGE)
  }
  if (parsed.values.print) {
    process.stdout.write(OTS_PROVISION_SCRIPT)
    return 0
  }
  if (!parsed.values.project || !parsed.values.compose) {
    process.stderr.write("Provide --print or both --project and --compose.\n")
    return 2
  }
  const output = provisionOtsContainer({
    project: parsed.values.project,
    composeFile: parsed.values.compose,
    https: parsed.values.https
  })
  process.stdout.write(output)
  return 0
}

if (isMainModule(import.meta.url)) {
  process.exitCode = main()
}
