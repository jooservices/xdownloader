#!/usr/bin/env bash
# Writes the time of every finished step of the running job into the job summary.
# Needs GH_TOKEN and the GitHub Actions environment; the step of this script is still running and is not listed.
set -euo pipefail
summary="${GITHUB_STEP_SUMMARY:-/dev/stdout}"
{
  echo "### Step times: ${GITHUB_JOB} on ${RUNNER_OS}"
  echo
  echo "| Step | Seconds |"
  echo "| --- | ---: |"
  gh api "repos/${GITHUB_REPOSITORY}/actions/runs/${GITHUB_RUN_ID}/attempts/${GITHUB_RUN_ATTEMPT}/jobs" --paginate \
    --jq '.jobs[] | select(.runner_name==env.RUNNER_NAME) | .steps[] | select(.started_at!=null and .completed_at!=null) | "| \(.name) | \((.completed_at|fromdate)-(.started_at|fromdate)) |"'
} >> "$summary"
