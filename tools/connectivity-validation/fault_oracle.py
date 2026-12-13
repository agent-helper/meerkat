"""Scenario assertions independent of the echo integrity result."""
def validate(case, records):
    final = [r for r in records if r.get('status') == 'PASS']
    if len(final) != 1 or final[0].get('bytes') != 4194304 or final[0].get('exporter_match') is not True:
        raise ValueError('missing complete integrity/exporter result')
    if not records or records[-1].get('exit_code') != 0:
        raise ValueError('client did not exit successfully')
    change = next(r['elapsed'] for r in records if r.get('event') == 'fault-change')
    restore = next(r['elapsed'] for r in records if r.get('event') == 'restore')
    progress = [r for r in records if r.get('event') == 'progress']
    def points(path, lo, hi):
        return [r for r in progress if r['path'] == path and lo <= r['elapsed_ms']/1000 < hi]
    if case == 'udp-recovery':
        if not points('relay', 0, change) or not points('direct', change, float('inf')):
            raise ValueError('relay-to-direct transition not observed')
    elif case == 'udp-loss':
        during = points('relay', change, restore)
        if not points('direct', 0, change) or len(during) < 2 or during[-1]['bytes'] <= during[0]['bytes']:
            raise ValueError('no advancing relay transfer while UDP was blocked')
    elif case == 'relay-restart':
        before=points('relay',0,change);after=points('relay',restore,float('inf'))
        if not before or not after or after[-1]['bytes'] <= before[-1]['bytes']:
            raise ValueError('no relay transfer before stop and after restart')
    else:raise ValueError('unknown case')
    return 'PASS'
