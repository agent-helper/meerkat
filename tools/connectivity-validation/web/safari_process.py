"""A process-list delta is deliberately never accepted as page ownership."""
def select_automation_webcontent(baseline, current):
    raise RuntimeError(
        'BLOCKED: Safari WebDriver does not provide a verified page-to-PID mapping; '
        'a unique new WebContent PID is insufficient ownership evidence'
    )
