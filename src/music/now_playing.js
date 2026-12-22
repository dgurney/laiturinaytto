// JavaScript for Automation. Read MediaRemote without launching or scripting players.
if (!$.NSBundle.bundleWithPath('/System/Library/PrivateFrameworks/MediaRemote.framework').load) {
    throw Error('Cannot load MediaRemote')
}

// JXA passes ObjC.block callbacks to C functions as Objective-C objects.
ObjC.bindFunction('MRMediaRemoteRegisterForNowPlayingNotifications', ['void', ['id']])
ObjC.bindFunction('MRMediaRemoteGetLocalOrigin', ['id', []])
ObjC.bindFunction('MRMediaRemoteGetNowPlayingClients', ['void', ['id', 'id']])
ObjC.bindFunction('MRMediaRemoteGetPlaybackStateForPlayer', ['void', ['id', 'id', 'id']])
ObjC.bindFunction('MRMediaRemoteGetNowPlayingInfoForPlayer', ['void', ['id', 'bool', 'id', 'id']])
// Pass the native completion block unchanged. JXA's method bridge wraps it again.
ObjC.bindFunction('objc_msgSend', ['void', ['id', 'SEL', 'id', 'id']])

const queue = $.NSOperationQueue.mainQueue.underlyingQueue
const origin = $.MRMediaRemoteGetLocalOrigin()
const PlayerPath = $.NSClassFromString('MRPlayerPath')
const Request = $.NSClassFromString('MRNowPlayingRequest')
const lastPlaying = $.NSSelectorFromString('requestLastPlayingDateOnQueue:completion:')
const hasLastPlaying = !Request.isNil() && Request.instancesRespondToSelector(lastPlaying)
const notifications = $.NSNotificationCenter.defaultCenter
const output = $.NSFileHandle.fileHandleWithStandardOutput
const input = $.NSFileHandle.fileHandleWithStandardInput

let closed = false
let changed = true
notifications.addObserverForNameObjectQueueUsingBlock(
    $.NSFileHandleDataAvailableNotification, input, $.NSOperationQueue.mainQueue,
    () => { closed = true })
input.waitForDataInBackgroundAndNotify
for (const event of ['Info', 'Application', 'ApplicationIsPlaying']) {
    notifications.addObserverForNameObjectQueueUsingBlock(
        'kMRMediaRemoteNowPlaying' + event + 'DidChangeNotification', $(), $.NSOperationQueue.mainQueue,
        () => { changed = true })
}
$.MRMediaRemoteRegisterForNowPlayingNotifications(queue)

function waitFor(done, seconds) {
    const deadline = $.NSDate.dateWithTimeIntervalSinceNow(seconds)
    while (!closed && !done() && deadline.timeIntervalSinceNow > 0) {
        $.NSRunLoop.currentRunLoop.runModeBeforeDate($.NSDefaultRunLoopMode, deadline)
    }
}

// ObjC.block describes a JS function. Passing it directly to a C function
// leaks a new native block on each call. Bridge it once through NSArray.
function callback(types, receive) {
    const block = ObjC.block(['void', types], receive)
    return $.NSArray.arrayWithObject(block).firstObject
}

let clients, state, info, lastPlayingDate
const receiveClients = callback(['id'], result => { clients = result })
const receiveState = callback(['unsigned int'], result => { state = result })
const receiveInfo = callback(['id', 'id'], result => { info = result })
const receiveLastPlaying = callback(['id'], result => { lastPlayingDate = result })

function pausedAt(path) {
    if (!hasLastPlaying) return
    lastPlayingDate = undefined
    const request = Request.alloc.initWithPlayerPath(path)
    $.objc_msgSend(request, lastPlaying, queue, receiveLastPlaying)
    waitFor(() => lastPlayingDate !== undefined, 1)
    if (closed) return
    if (lastPlayingDate === undefined) throw Error('MediaRemote pause time timed out')
    return lastPlayingDate.js?.getTime()
}

function track(client) {
    const path = PlayerPath.alloc.initWithOriginClientPlayer(origin, client, $())
    state = info = undefined
    $.MRMediaRemoteGetPlaybackStateForPlayer(path, queue, receiveState)
    $.MRMediaRemoteGetNowPlayingInfoForPlayer(path, false, queue, receiveInfo)
    waitFor(() => state !== undefined && info !== undefined, 1)
    if (closed) return null
    if (state === undefined || info === undefined) throw Error('MediaRemote player timed out')
    if (info.isNil()) return null
    const get = key => info.objectForKey('kMRMediaRemoteNowPlayingInfo' + key).js
    return {
        state,
        observed: Date.now(),
        title: get('Title'),
        artist: get('Artist'),
        position: get('ElapsedTime'),
        timestamp: get('Timestamp')?.getTime(),
        paused_at: state === 2 ? pausedAt(path) : undefined,
        duration: get('Duration'),
        rate: get('PlaybackRate'),
    }
}

function snapshot() {
    clients = undefined
    $.MRMediaRemoteGetNowPlayingClients(queue, receiveClients)
    waitFor(() => clients !== undefined, 1)
    if (closed) return
    if (clients === undefined) throw Error('MediaRemote client list timed out')
    const players = Object.create(null)
    for (let i = 0; i < clients.count; i++) {
        const client = clients.objectAtIndex(i)
        // WebKit browsers share a helper. Use the owning app to distinguish them.
        const id = client.parentApplicationBundleIdentifier.js || client.bundleIdentifier.js
        if (id) players[id] = track(client)
    }
    if (!closed) output.writeData($(JSON.stringify(players) + '\n').dataUsingEncoding($.NSUTF8StringEncoding))
}

while (!closed) {
    changed = false
    snapshot()
    // Background players can change without a notification from the active one.
    waitFor(() => changed, 5)
}
