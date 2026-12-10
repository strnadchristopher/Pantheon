"""Explain and run profile-owned resource cleanup."""

import json


def _cleanup(args):
    from agent.janitor.ledger import Ledger
    from agent.janitor.service import run, status

    if args.purge and not args.apply:
        raise SystemExit("Use --apply --purge to explicitly bypass retention age.")
    if args.audit:
        rows = Ledger().audit()
        if args.json:
            print(json.dumps(rows, indent=2))
        else:
            for row in rows:
                print(f"{row['outcome']:12} {row['path']}  [{row['reason']}; {row['bytes_freed']} bytes]")
                if row.get("repo"):
                    print(f"             Repository {row['repo']} | Branch {row['branch'] or '(detached)'} | HEAD {row['head']}")
        return
    if args.status:
        print(json.dumps(status(), indent=2))
        return
    result = run(apply=args.apply, purge=args.purge)
    if args.json:
        print(json.dumps(result, indent=2))
    else:
        for item in result["items"]:
            print(f"{item['action']:12} {item['path']}  [{item['reason']}; {item['bytes']} bytes]")
        if args.apply:
            print(f"Removed {result['removed']} items, freed approximately {result['bytes_freed']} bytes.")
        else:
            print("Dry run. Use --apply to remove eligible items.")
    if result["errors"]:
        raise SystemExit(1)


def build_cleanup_parser(subparsers):
    parser = subparsers.add_parser("cleanup", help="Review or remove stale agent-owned files")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--apply", action="store_true", help="Remove eligible resources")
    mode.add_argument("--status", action="store_true", help="Show settings and the most recent applied run")
    mode.add_argument("--audit", action="store_true", help="Show the 100 most recent removal records")
    parser.add_argument("--purge", action="store_true", help="With --apply, bypass the retention period")
    parser.add_argument("--json", action="store_true", help="Print the cleanup decision report as JSON")
    parser.set_defaults(func=_cleanup)
