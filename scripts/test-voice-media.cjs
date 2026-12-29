// node --test scripts/test-voice-media.cjs
// Execute the embedded script in isolation. All devices, transport and time are simulated.
const test = require('node:test');
const assert = require('node:assert/strict');
const { readFileSync } = require('node:fs');
const { join } = require('node:path');
const { setImmediate: flush } = require('node:timers/promises');
const vm = require('node:vm');

const page = readFileSync(join(__dirname, '../src/voice/media.html'), 'utf8');
const script = new vm.Script(page.match(/<script>([\s\S]*?)<\/script>/)[1]);
const origin = 'https://voice.dash.invalid/index.html';
const peer = {microphone: true, peer: '456'};
const open = {muted: false, deafened: false};
const muted = {muted: true, deafened: false};
const deafened = {muted: true, deafened: true};
const offer = [
    'v=0', 'o=- 123 2 IN IP4 127.0.0.1', 's=-', 't=0 0', 'a=group:BUNDLE 0',
    'm=audio 9 UDP/TLS/RTP/SAVPF 111', 'c=IN IP4 0.0.0.0', 'a=mid:0', 'a=sendrecv',
    'a=rtcp:9 IN IP4 0.0.0.0', 'a=rtpmap:111 opus/48000/2', 'a=fmtp:111 minptime=10', ''
].join('\r\n');
const relay = (address = '155.133.255.1') =>
    offer + 'a=candidate:1 1 UDP 42 ' + address + ' 5000 typ host\r\n';
// Plan B audio-only reply as seen in Steam Chat, with synthetic session data.
const steam = readFileSync(join(__dirname, '../src/voice/host/relay.sdp'), 'utf8')
    .trimEnd().replace(/\r?\n/g, '\r\n') + '\r\n';

function fixture(href = origin) {
    let receive, timer, interval, now = 0;
    const f = {
        events: [], requests: [], played: 0,
        mic: {enabled: true, stop() { this.stopped = true; }},
        stream: {getTracks: () => [f.mic], getAudioTracks: () => [f.mic]},
        capture: () => f.stream,
        async send(type, args) {
            receive({data: JSON.stringify({type, ...args})});
            await flush();
        },
        advance(ms) {
            const end = now + ms;
            while (interval && interval.at <= end && (!timer || interval.at < timer.at)) {
                now = interval.at;
                interval.at += interval.ms;
                interval.run();
            }
            now = end;
            if (timer && timer.at <= now) timer.run();
        },
        get now() { return now; },
        get sampling() { return !!interval; }
    };
    const env = {
        location: {href},
        chrome: {webview: {
            postMessage: value => f.events.push(JSON.parse(value)),
            addEventListener: (_, fn) => { receive = fn; }
        }},
        navigator: {userAgent: 'Chrome/150.0', mediaDevices: {
            getUserMedia(options) { f.requests.push(options); return f.capture(); }
        }},
        addEventListener: (name, fn) => { f[name] = fn; },
        setTimeout: (run, ms) => timer = {run, at: now + ms},
        clearTimeout: id => { if (id === timer) timer = null; },
        performance: {now: () => now},
        setInterval(run, ms) {
            assert.ok(!interval && ms >= 100);
            return interval = {run, ms, at: now + ms};
        },
        clearInterval: id => { if (id === interval) interval = null; },
        Audio: class {
            constructor() { f.audio = this; }
            async play() { this.paused = false; f.played++; }
            pause() { this.paused = true; }
        },
        AudioContext: class {
            createMediaStreamDestination() { return {stream: f.stream}; }
            async close() { f.closed = true; }
        },
        MediaStream: class {
            constructor(tracks) { this.getAudioTracks = () => tracks; }
        },
        RTCIceCandidate: class {
            constructor({candidate}) {
                const parts = candidate.split(' ');
                this.address = parts[4];
                this.port = Number(parts[5]);
                const index = parts.indexOf('raddr');
                this.relatedAddress = index < 0 ? null : parts[index + 1];
            }
        },
        RTCPeerConnection: class {
            constructor(options) { f.pc = this; this.options = options; }
            addTrack(track) { this.initiallyMuted = !track.enabled; }
            async createOffer() { return {sdp: f.offer ?? offer}; }
            async createAnswer() { return {type: 'answer', sdp: 'private'}; }
            async setLocalDescription(value) { this.local = value; }
            async setRemoteDescription(value) { this.remote = value; }
            getTransceivers() { return [{mid: '0-1', receiver: {track: 'friend'}}]; }
            connect() { this.iceConnectionState = 'completed'; this.oniceconnectionstatechange(); }
            close() { this.closed = true; }
        }
    };
    env.top = env.window = env;
    script.runInNewContext(env);
    return f;
}

test('only the local page arms the bridge, microphone requires an explicit peer', async () => {
    assert.deepEqual(fixture(origin + '?other').events, []);
    const f = fixture();
    assert.deepEqual(f.events, [{type: 'ready'}]);
    await f.send('start', {microphone: true});
    assert.equal(f.requests.length, 0);
    assert.deepEqual(f.events.at(-1), {type: 'error', reason: 'protocol'});
});

test('offline offer uses no mic, relay or speakers and never exports local candidates', async () => {
    const f = fixture();
    await f.send('start', {microphone: false});
    assert.equal(f.requests.length, 0);
    assert.equal(f.pc.options.iceServers.length, 0);
    assert.equal(f.pc.options.iceTransportPolicy, 'relay');
    assert.equal(f.events.at(-1).type, 'offer');
    assert.match(f.events.at(-1).sdp, /a=fmtp:111 minptime=10;useinbandfec=1;usedtx=1\r\n/);
    assert.doesNotMatch(f.events.at(-1).sdp, /candidate:/);
    await f.send('stop');
    assert.equal(f.events.at(-1).type, 'stopped');
    assert.ok(f.closed && f.mic.stopped && f.pc.closed);
    assert.equal(f.played, 0);
    for (const unsafe of [relay('192.168.1.1'), offer.replace('0.0.0.0', '192.168.1.1')]) {
        const check = fixture();
        check.offer = unsafe;
        await check.send('start', {microphone: false});
        assert.deepEqual(check.events.at(-1), {type: 'error', reason: 'media'});
    }
});

test('ICE alone never opens the mic or speakers, only the selected peer is played after live', async () => {
    const f = fixture();
    await f.send('start', peer);
    assert.equal(f.requests[0].video, false);
    assert.ok(f.pc.initiallyMuted);
    await f.send('answer', {sdp: relay()});
    f.pc.connect();
    assert.deepEqual(f.events.slice(-2), [{type: 'applied'}, {type: 'connected'}]);
    const sdp = relay() + 'a=ssrc:10 msid:Self-1-10\r\na=ssrc:20 msid:Peer-1-123-20\r\n' +
                'a=ssrc:30 msid:Peer-1-456-30\r\n';
    await f.send('description', {version: 1, sdp});
    assert.deepEqual(f.events.at(-1), {type: 'ack', version: 1});
    assert.equal(f.pc.local.type, 'answer');
    assert.doesNotMatch(f.pc.remote.sdp, /Self-|Peer-1-123-/);
    assert.match(f.pc.remote.sdp, /a=ssrc:30 msid:Peer-1-456-30/);
    assert.equal(f.mic.enabled, false);
    assert.equal(f.played, 0);
    await f.send('live', open);
    assert.deepEqual(f.events.at(-1), {type: 'live', ...open});
    assert.ok(f.mic.enabled);
    assert.equal(f.played, 1);
    await f.send('live', muted);
    assert.deepEqual(f.events.at(-1), {type: 'live', ...muted});
    assert.equal(f.mic.enabled, false);
    assert.deepEqual([...f.audio.srcObject.getAudioTracks()], ['friend']);
    await f.send('description', {version: 2, sdp: relay()});
    assert.equal(f.audio.srcObject, null);
    assert.match(f.pc.remote.sdp, /a=inactive/);
    await f.send('description', {version: 3, sdp: relay() + 'a=ssrc:40 cname:voice\r\n', peer_ssrcs: [40]});
    assert.equal(f.played, 2);
    f.pagehide();
    assert.ok(f.pc.closed && f.mic.stopped && !f.audio.srcObject);
});

test('Steam Plan B answer and reoffers keep the actual WebView2 MID and BUNDLE', async () => {
    for (const mid of ['0', '7']) {
        const f = fixture();
        f.offer = offer.replace('BUNDLE 0', 'BUNDLE ' + mid).replace('mid:0', 'mid:' + mid);
        await f.send('start', peer);
        await f.send('answer', {sdp: steam});
        assert.deepEqual(f.events.at(-1), {type: 'applied'});
        const expected = steam.replace('BUNDLE audio', 'BUNDLE ' + mid).replace('mid:audio', 'mid:' + mid);
        assert.equal(f.pc.remote.sdp, expected + 'a=msid:-\r\n');
        const sdp = steam + 'a=ssrc:10 msid:Self-1-10\r\na=ssrc:30 msid:Peer-1-456-30 track\r\n';
        await f.send('description', {version: 1, sdp});
        assert.deepEqual(f.events.at(-1), {type: 'ack', version: 1});
        assert.ok(f.pc.remote.sdp.includes('a=group:BUNDLE ' + mid + ' ' + mid + '-1\r\n'));
        assert.ok(f.pc.remote.sdp.includes('a=mid:' + mid + '-1\r\n'));
        assert.doesNotMatch(f.pc.remote.sdp, /a=mid:audio|Self-/);
        assert.equal(f.mic.enabled, false);
        assert.equal(f.played, 0);
    }
});

test('loss of ICE or peer connection stops audio even when live beats the state event', async () => {
    for (const field of ['iceConnectionState', 'connectionState']) {
        for (const state of ['disconnected', 'closed', 'failed']) {
            for (const eventFirst of [true, false]) {
                const f = fixture();
                await f.send('start', peer);
                await f.send('answer', {sdp: relay()});
                f.pc.connect();
                if (eventFirst) await f.send('live', open);
                f.pc[field] = state;
                if (eventFirst) {
                    if (field === 'iceConnectionState') f.pc.oniceconnectionstatechange();
                    else f.pc.onconnectionstatechange();
                } else {
                    await f.send('live', open);
                    assert.equal(f.mic.enabled, false);
                    assert.equal(f.events.some(e => e.type === 'live'), false);
                }
                assert.deepEqual(f.events.at(-1), {type: 'error', reason: 'connection'});
                assert.ok(f.mic.stopped && f.pc.closed);
            }
        }
    }
});

test('live mute takes effect immediately while a description update is awaiting WebRTC', async () => {
    const f = fixture();
    await f.send('start', peer);
    await f.send('answer', {sdp: relay()});
    f.pc.connect();
    await f.send('live', open);
    let resume;
    f.pc.createAnswer = () => new Promise(resolve => { resume = resolve; });
    await f.send('description', {version: 4, sdp: relay()});
    await f.send('live', muted);
    assert.equal(f.mic.enabled, false);
    assert.deepEqual(f.events.at(-1), {type: 'live', ...muted});
    resume({type: 'answer', sdp: 'private'});
    await flush();
    assert.equal(f.mic.enabled, false);
    assert.deepEqual(f.events.at(-1), {type: 'ack', version: 4});
});

const friend = relay() + 'a=ssrc:30 msid:Peer-1-456-30\r\n';

async function connectedCall(controls, receiver) {
    const f = fixture();
    await f.send('start', peer);
    await f.send('answer', {sdp: relay()});
    f.pc.connect();
    if (receiver) f.pc.getTransceivers = () => [{mid: '0-1', receiver}];
    await f.send('description', {version: 1, sdp: friend});
    await f.send('live', controls);
    assert.deepEqual(f.events.at(-1), {type: 'live', ...controls});
    return f;
}

test('only fresh peer speech crosses the bridge as boolean transitions, even with our mic muted', async () => {
    let reads = 0;
    const sample = {source: 30, timestamp: 0, audioLevel: 0.008};
    const receiver = {
        track: {},
        getSynchronizationSources() {
            reads++;
            return [{source: 99, timestamp: f.now, audioLevel: 1}, sample];
        }
    };
    const f = await connectedCall(muted, receiver);
    const events = () => f.events.filter(e => e.type === 'speaking');
    f.advance(500);
    assert.equal(reads, 4);
    assert.deepEqual(events(), []);
    sample.audioLevel = 0.09;
    f.advance(125); // An old loud packet cannot start the indicator.
    assert.deepEqual(events(), []);
    sample.timestamp = f.now;
    f.advance(375);
    assert.deepEqual(events(), [{type: 'speaking', active: true}]);
    f.advance(125);
    assert.deepEqual(events(), [{type: 'speaking', active: true}, {type: 'speaking', active: false}]);
    assert.equal(f.mic.enabled, false);
    sample.timestamp = f.now;
    f.advance(125);
    assert.equal(events().at(-1).active, true);
    await f.send('live', deafened);
    assert.equal(events().at(-1).active, false);
    assert.equal(f.sampling, false);
    await f.send('live', muted);
    f.advance(125);
    assert.equal(events().length, 4);
    sample.timestamp = f.now;
    f.advance(125);
    assert.equal(events().at(-1).active, true);
    await f.send('description', {version: 2, sdp: relay()});
    assert.equal(events().at(-1).active, false);
    assert.equal(f.sampling, false);
});

test('speech metrics are optional and cannot interrupt a call or outlive the session', async () => {
    const noMetrics = await connectedCall(open);
    assert.equal(noMetrics.sampling, false);
    for (const end of ['failed', 'expired', 'ended']) {
        const receiver = {
            track: {},
            getSynchronizationSources: () => [{source: 30, timestamp: f.now, audioLevel: 0.2}]
        };
        const f = await connectedCall(open, receiver);
        f.advance(125);
        assert.deepEqual(f.events.at(-1), {type: 'speaking', active: true});
        if (end === 'failed') {
            receiver.getSynchronizationSources = () => { throw Error('unavailable'); };
            f.advance(125);
            assert.ok(f.mic.enabled && f.audio.srcObject && !f.pc.closed);
            assert.deepEqual(f.events.at(-1), {type: 'speaking', active: false});
        } else if (end === 'expired') {
            f.advance(12000);
            assert.deepEqual(f.events.at(-1), {type: 'error', reason: 'connection'});
        } else {
            await f.send('stop');
            assert.deepEqual(f.events.at(-1), {type: 'stopped'});
        }
        assert.equal(f.sampling, false);
        assert.deepEqual(f.events.filter(e => e.type === 'speaking').map(e => e.active), [true, false]);
    }
});

test('deafen cuts both directions during negotiation and restores only the latest peer track', async () => {
    for (const previous of [open, muted]) {
        const f = await connectedCall(previous);
        assert.equal(f.played, 1);
        assert.equal(f.mic.enabled, !previous.muted);
        let resume;
        f.pc.createAnswer = () => new Promise(resolve => { resume = resolve; });
        await f.send('description', {version: 2, sdp: friend, ...open});
        await f.send('live', deafened);
        assert.deepEqual(f.events.at(-1), {type: 'live', ...deafened});
        assert.equal(f.mic.enabled, false);
        assert.ok(f.audio.muted && f.audio.paused && !f.audio.srcObject);
        f.pc.getTransceivers = () => [{mid: '0-1', receiver: {track: 'replacement'}}];
        resume({type: 'answer', sdp: 'private'});
        await flush();
        assert.deepEqual(f.events.at(-1), {type: 'ack', version: 2});
        assert.equal(f.mic.enabled, false);
        assert.equal(f.played, 1);
        assert.equal(f.audio.srcObject, null);
        await f.send('live', previous);
        assert.deepEqual(f.events.at(-1), {type: 'live', ...previous});
        assert.equal(f.mic.enabled, !previous.muted);
        assert.equal(f.audio.muted, false);
        assert.deepEqual([...f.audio.srcObject.getAudioTracks()], ['replacement']);
        assert.equal(f.played, 2);
        assert.equal(f.requests.length, 1);
        await f.send('stop');
        assert.ok(f.pc.closed && f.mic.stopped && !f.audio.srcObject);
    }
});

test('deafen requires applied SDP, connected ICE and explicit consistent booleans', async () => {
    for (const applied of [false, true]) {
        const f = fixture();
        await f.send('start', peer);
        if (applied) await f.send('answer', {sdp: relay()});
        else f.pc.connect();
        await f.send('live', deafened);
        assert.deepEqual(f.events.at(-1), {type: 'error', reason: 'protocol'});
        assert.ok(f.pc.closed && f.mic.stopped && !f.mic.enabled);
        assert.equal(f.played, 0);
    }
    for (const invalid of [{muted: false}, {muted: true, deafened: 'false'},
                            {muted: false, deafened: true}, {muted: 0, deafened: false}]) {
        const f = await connectedCall(deafened);
        await f.send('live', invalid);
        assert.deepEqual(f.events.at(-1), {type: 'error', reason: 'protocol'});
        assert.ok(f.pc.closed && f.mic.stopped && !f.mic.enabled);
        assert.equal(f.played, 0);
    }
});

test('remote descriptions cannot unmute a deafened call or resurrect a departed speaker', async () => {
    const f = await connectedCall(deafened);
    await f.send('description', {version: 2, sdp: friend, ...open});
    assert.equal(f.mic.enabled, false);
    assert.equal(f.played, 0);
    await f.send('description', {version: 3, sdp: relay(), ...open});
    await f.send('live', muted);
    assert.equal(f.mic.enabled, false);
    assert.equal(f.played, 0);
    await f.send('description', {version: 4, sdp: friend, ...deafened});
    assert.equal(f.played, 1);
    assert.equal(f.audio.muted, false);
});

test('restoring audio fails closed on ICE loss, ended input or failed playback', async () => {
    for (const reason of ['connection', 'mic', 'media']) {
        const f = await connectedCall(deafened);
        if (reason === 'connection') f.pc.iceConnectionState = 'failed';
        if (reason === 'mic') f.mic.readyState = 'ended';
        if (reason === 'media') f.audio.play = async () => { throw Error('unavailable'); };
        await f.send('live', open);
        assert.deepEqual(f.events.at(-1), {type: 'error', reason});
        assert.ok(f.pc.closed && f.mic.stopped && !f.mic.enabled && !f.audio.srcObject);
    }
});

test('lease renewal and expiry stop a live microphone without a host stop command', async () => {
    const f = fixture();
    await f.send('start', peer);
    await f.send('answer', {sdp: relay()});
    f.pc.connect();
    await f.send('live', open);
    f.advance(8000);
    await f.send('lease');
    assert.deepEqual(f.events.at(-1), {type: 'alive'});
    f.advance(11999);
    assert.ok(f.mic.enabled && !f.mic.stopped);
    f.advance(1);
    assert.ok(f.mic.stopped && f.pc.closed);
    assert.deepEqual(f.events.at(-1), {type: 'error', reason: 'connection'});
});

test('capture failures report only a safe reason and never start WebRTC', async () => {
    for (const [name, reason] of [
        ['NotAllowedError', 'mic_denied'], ['SecurityError', 'mic_denied'],
        ['NotFoundError', 'mic_missing'], ['NotReadableError', 'mic_busy'],
        ['UnknownError', 'mic']
    ]) {
        const f = fixture();
        f.capture = async () => { throw Object.assign(Error('private device'), {name}); };
        await f.send('start', peer);
        f.advance(13000);
        assert.deepEqual(f.events, [{type: 'ready'}, {type: 'error', reason}]);
        assert.equal(f.requests.length, 1);
        assert.equal(f.pc, undefined);
        assert.equal(f.played, 0);
    }
});

test('empty or already-ended microphone streams are released before creating an offer', async () => {
    for (const empty of [true, false]) {
        const f = fixture();
        if (empty) f.stream.getAudioTracks = () => [];
        else f.mic.readyState = 'ended';
        await f.send('start', peer);
        assert.deepEqual(f.events, [{type: 'ready'}, {type: 'error', reason: 'mic_missing'}]);
        assert.ok(f.mic.stopped && !f.pc);
        assert.equal(f.played, 0);
    }
});

test('late microphone permission after stop releases the track without starting ICE', async () => {
    const f = fixture();
    let allow;
    f.capture = () => new Promise(resolve => { allow = resolve; });
    await f.send('start', peer);
    await f.send('stop');
    allow(f.stream);
    await flush();
    assert.ok(f.mic.stopped && !f.pc);
    assert.deepEqual(f.events, [{type: 'ready'}, {type: 'stopped'}]);
});

test('reject unsafe ICE, non-audio descriptions and endpoint switches before applying them', async () => {
    const invalid = ['127.0.0.1', '10.0.0.1', '100.64.1.1', '172.20.1.1', '192.168.1.1',
                     '169.254.1.1', '224.0.0.1', 'host.local', '::1'].map(relay);
    invalid.push(offer, relay() + 'm=video 9 UDP/TLS/RTP/SAVPF 96\r\n',
                 steam + 'a=mid:0\r\n', steam.replace('a=mid:audio', 'a=mid:video'),
                 steam.replace('BUNDLE audio', 'BUNDLE audio video'),
                 steam.replace('BUNDLE audio', 'BUNDLE audio\r\na=group:BUNDLE 0'),
                 relay().replace('typ host', 'typ srflx raddr 10.1.1.1 rport 5000'));
    for (const sdp of invalid) {
        const f = fixture();
        await f.send('start', peer);
        await f.send('answer', {sdp});
        assert.deepEqual(f.events.at(-1), {type: 'error', reason: 'protocol'});
        assert.ok(f.mic.stopped && f.pc.closed && !f.pc.remote);
    }
    const f = fixture();
    await f.send('start', peer);
    await f.send('answer', {sdp: relay()});
    await f.send('description', {version: 2, sdp: relay('155.133.255.2')});
    assert.deepEqual(f.events.at(-1), {type: 'error', reason: 'protocol'});
    assert.equal(f.pc.remote.type, 'answer');
});

test('only relay ports offered for that address can be used after negotiation', async () => {
    const f = fixture();
    await f.send('start', peer);
    const second = 'a=candidate:2 1 UDP 41 155.133.255.1 5001 typ host\r\n';
    const other = 'a=candidate:3 1 UDP 40 155.133.255.2 5002 typ host\r\n';
    await f.send('answer', {sdp: relay() + second + other});
    await f.send('description', {version: 1, sdp: offer + second});
    assert.deepEqual(f.events.at(-1), {type: 'ack', version: 1});
    const accepted = f.pc.remote;
    await f.send('description', {version: 2, sdp: relay() + second.replace('5001', '5002')});
    assert.deepEqual(f.events.at(-1), {type: 'error', reason: 'protocol'});
    assert.equal(f.pc.remote, accepted);
    assert.ok(f.mic.stopped && f.pc.closed);
});
