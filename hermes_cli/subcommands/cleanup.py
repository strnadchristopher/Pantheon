"""Explain and run profile-owned resource cleanup."""

import json


def _cleanup(args):
    from agent.janitor.service import run, status

    if args.status:
        print(json.dumps(status(), indent=2))
        return
    if args.purge and not args.apply:
        raise SystemExit("Use --apply --purge to explicitly bypass retention age.")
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
    parser.add_argument("--apply", action="store_true", help="Remove eligible resources")
    parser.add_argument("--purge", action="store_true", help="With --apply, bypass the retention period")
    parser.add_argument("--status", action="store_true", help="Show settings and the most recent applied run")
    parser.add_argument("--json", action="store_true", help="Print the cleanup decision report as JSON")
    parser.set_defaults(func=_cleanup)
