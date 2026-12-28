"""Resolve only an explicit package request; never fetch data or credentials."""
import os
import re


def resolve_run_id(env, dispatch_run_id):
    source = env.get("GITHUB_SHA", "")
    ref = env.get("GITHUB_REF", "")
    event = env.get("GITHUB_EVENT_NAME")
    if (env.get("GITHUB_REPOSITORY") != "obra/photo-management"
            or not re.fullmatch(r"[0-9a-f]{40}", source)):
        raise ValueError("requires an exact repository source identity")
    if event == "workflow_dispatch" and ref == "refs/heads/main":
        run = dispatch_run_id
    elif (event == "create" and env.get("GITHUB_REF_TYPE") == "branch"
          and env.get("GITHUB_ACTOR") == "obra" and env.get("GITHUB_TRIGGERING_ACTOR") == "obra"
          and dispatch_run_id == ""):
        prefix = f"refs/heads/dot/nima-embed-{source}-"
        if not ref.startswith(prefix):
            raise ValueError("wrong explicit embedded request ref")
        run = ref[len(prefix):]
    else:
        raise ValueError("not an explicit embedded request")
    if not re.fullmatch(r"[1-9][0-9]{0,19}", run):
        raise ValueError("invalid qualification run ID")
    return run


if __name__ == "__main__":
    # Shell redirects this single strictly numeric output to the step's output.
    print(f"run_id={resolve_run_id(os.environ, os.environ.get('DISPATCH_RUN_ID', ''))}")
