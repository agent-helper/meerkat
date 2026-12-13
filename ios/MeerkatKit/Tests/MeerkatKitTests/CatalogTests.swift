import XCTest
import Foundation
@testable import MeerkatKit

@MainActor
final class CatalogTests: XCTestCase {
    func testTypedRequestGoesOutAsProtobufAndAHostRefusalThrowsItsCode() async throws {
        let transport = FakeTransport(); let client = BridgeClient(); client.connect(transport)
        var sessions = Meerkat_V1_SessionsRequest(); sessions.offset = 3
        var read = Meerkat_V1_CatalogRequest(); read.kind = .sessions(sessions)
        let task = Task { try await client.send(.catalog(read)) }
        await eventually { transport.sent.count == 1 }
        let request = try XCTUnwrap(clientMessage(transport.sent[0]).request)
        XCTAssertEqual(request.kind, .catalog(read))
        var reply = Meerkat_V1_CatalogReply(); reply.kind = try CatalogFixture.sessions(#"{"next":"50"}"#)
        client.receive(id: request.id, result: .typed(TypedResult(result: .catalog(reply))))
        let result = try await task.value
        XCTAssertEqual(result, .catalog(reply))

        let refused = Task { try await client.send(.catalog(read)) }
        await eventually { transport.sent.count == 2 }
        let second = try XCTUnwrap(clientMessage(transport.sent[1]).request)
        client.receive(id: second.id, result: .error("busy"))
        do { _ = try await refused.value; XCTFail("refused") } catch { XCTAssertEqual(error as? BridgeFailure, .host("busy")) }

        // An answer of another kind is not what was asked for.
        let other = Task { try await client.send(.catalog(read)) }
        await eventually { transport.sent.count == 3 }
        client.receive(id: try XCTUnwrap(clientMessage(transport.sent[2]).request).id, result: .subscribed(updatesVersion: 1))
        do { _ = try await other.value; XCTFail("other") } catch { XCTAssertEqual(error as? BridgeFailure, .host("invalid_response")) }
    }
    func testCatalogReplyDecodesAsTypedResult() throws {
        var reply = Meerkat_V1_CatalogReply(); reply.kind = try CatalogFixture.projects(#"{"no_projects":true}"#)
        var wire = Meerkat_V1_Reply(); wire.id = "1"; wire.result = .catalog(reply)
        XCTAssertEqual(try HostMessage(frame: Frames.frame(.reply(wire))),
                       .reply(id: "1", result: .typed(TypedResult(result: .catalog(reply))), hostNow: nil))
    }
    func testListLoadsPagesOnDemandAndSeparatesProvidersWithSameID() async {
        var offsets:[UInt64]=[]
        let store = CatalogSessions(send: catalogSend { read in
            guard case let .sessions(request) = read else { throw BridgeFailure.host("unsupported") }
            XCTAssertEqual(request.limit, 50)
            offsets.append(request.offset)
            return try CatalogFixture.sessions(request.offset == 0
                ? #"{"sessions":[{"provider":"PROVIDER_CLAUDE","session_id":"same","title":"Claude title","cwd":"/tmp","status":"SESSION_STATUS_DONE","kind":"SESSION_KIND_HISTORY"}],"next":1}"#
                : #"{"sessions":[{"provider":"PROVIDER_CODEX","session_id":"same","title":"Codex title","cwd":"/tmp","status":"SESSION_STATUS_RUNNING","kind":"SESSION_KIND_SHARED"}]}"#)
        })
        await store.refresh()
        XCTAssertEqual(offsets, [0])
        XCTAssertEqual(store.sessions.count, 1)
        XCTAssertTrue(store.canLoadMore)
        await store.loadMore()
        XCTAssertEqual(offsets,[0,1]);XCTAssertEqual(store.sessions.count,2)
        XCTAssertFalse(store.canLoadMore)
        await store.refresh()
        XCTAssertEqual(offsets, [0, 1, 0, 1])
        XCTAssertEqual(store.sessions.count, 2)
        XCTAssertNotEqual(store.sessions[0].id,store.sessions[1].id)
        XCTAssertEqual(store.sessions[1].agentLabel,"Codex")
        XCTAssertEqual(store.sessions[1].status, "running")
        XCTAssertTrue(store.sessions[1].online)
        XCTAssertFalse(store.sessions[0].online)
    }
    func testSessionFromProtobufFallsBackForValuesThisBuildDoesNotKnow() throws {
        var pb = try CatalogFixture.session(#"{"provider":"PROVIDER_CODEX","session_id":"s","cwd":"/tmp","project_id":"/tmp","project_name":"tmp"}"#)
        pb.status = .UNRECOGNIZED(42); pb.kind = .UNRECOGNIZED(9)
        let session = try XCTUnwrap(CatalogSession(pb))
        XCTAssertEqual(session.status, "done"); XCTAssertEqual(session.statusText, "已完成")
        XCTAssertEqual(session.kind, "history")
        XCTAssertEqual(session.projectID, "/tmp"); XCTAssertEqual(session.projectLabel, "tmp")
        XCTAssertEqual(session.title, "tmp")
        pb.provider = .UNRECOGNIZED(7)
        XCTAssertNil(CatalogSession(pb))
        pb.provider = .unspecified
        XCTAssertNil(CatalogSession(pb))
        // No project: neither id nor name.
        let loose = try XCTUnwrap(CatalogSession(CatalogFixture.session(#"{"provider":"PROVIDER_CLAUDE","session_id":"x","cwd":"/a/b","temporary":true}"#)))
        XCTAssertNil(loose.projectID); XCTAssertNil(loose.projectName); XCTAssertTrue(loose.isTemporary)
    }
    func testListSkipsUnusableEntriesAcrossPagesButKeepsUntitledProjects() async {
        let store = CatalogSessions(send: catalogSend { read in
            if read.offset == 0 {
                return try CatalogFixture.sessions(#"{"sessions":[{"provider":"PROVIDER_CODEX","session_id":"missing","cwd":""},{"provider":"PROVIDER_CLAUDE","session_id":"no-directory","title":"clear-context"},{"provider":"PROVIDER_CODEX","session_id":"whitespace","cwd":"  \n "},{"provider":"PROVIDER_CODEX","session_id":"","cwd":"/tmp/project"},{"session_id":"no-provider","cwd":"/tmp/project"}],"next":5}"#)
            }
            return try CatalogFixture.sessions(#"{"sessions":[{"provider":"PROVIDER_CODEX","session_id":"valid","title":"","cwd":"/tmp/project","kind":"SESSION_KIND_HISTORY"}]}"#)
        })
        await store.refresh()
        XCTAssertTrue(store.canLoadMore)
        await store.loadMore()
        XCTAssertNil(store.error)
        XCTAssertTrue(store.loaded)
        XCTAssertEqual(store.sessions.map(\.sessionID), ["valid"])
        XCTAssertEqual(store.sessions.first?.title, "project")
    }

    func testDetailRefreshUpdatesStableRowAndLoadsEarlierMessages() async throws {
        var calls=0
        let session=try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"codex","session_id":"s","title":"task","cwd":"/tmp","status":"running","kind":"owned"}"#)))
        let detail=CatalogConversation(session:session,send:detailSend{request in
            calls+=1
            XCTAssertEqual(request.provider,.codex)
            if request.hasBefore, request.before==1 {
                return try Self.page(#"{"messages":[{"index":0,"message":{"role":"ROLE_USER","text":"prompt"}}],"total":2}"#)
            }
            return try Self.page(calls==1 ? #"{"messages":[{"index":1,"message":{"role":"ROLE_ASSISTANT","text":"partial"}}],"messages_start":1,"messages_from":1,"before":1,"total":2}"# : #"{"messages":[{"index":1,"message":{"role":"ROLE_ASSISTANT","text":"complete"}}],"messages_start":1,"messages_from":1,"before":1,"total":2}"#)
        })
        await detail.synchronize();let id=detail.transcript.timeline.items[0].id
        await detail.refreshChanges()
        XCTAssertEqual(detail.transcript.timeline.items[0].id,id)
        XCTAssertEqual(detail.transcript.timeline.items[0].content,.assistant("complete"))
        await detail.loadEarlier()
        XCTAssertEqual(detail.transcript.timeline.items.map(\.content),[.user("prompt",[]),.assistant("complete")])
    }
    func testCatalogUserMessageCarriesImages() async throws {
        let session=try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"codex","session_id":"s","title":"task","cwd":"/tmp","status":"idle","kind":"owned"}"#)))
        let detail=CatalogConversation(session:session,send:detailSend{_ in
            try Self.page(#"{"messages":[{"index":0,"message":{"role":"ROLE_USER","text":"t","images":[{"id":"a","media_type":"image/png","bytes":10,"width":4,"height":3}]}}],"total":1}"#)
        })
        await detail.synchronize()
        guard case let .user(text,images)=detail.transcript.timeline.items[0].content else{return XCTFail()}
        XCTAssertEqual(text,"t");XCTAssertEqual(images.count,1)
        XCTAssertEqual(images[0].sessionID,"s");XCTAssertEqual(images[0].messageIndex,0)
    }

    func testDetailShowsActivityEntriesAtTheirIndex() async throws {
        let session=try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"codex","session_id":"s","title":"task","cwd":"/tmp","status":"idle","kind":"owned","activity":true}"#)))
        let entry=try Meerkat_V1_Activity(jsonString:#"{"steps":[{"summary":"swift test","command":{"command":"swift test","description":"Run tests"}}]}"#)
        let detail=CatalogConversation(session:session,send:detailSend{request in
            XCTAssertTrue(request.activity)
            return try Self.page(#"{"messages":[{"index":0,"message":{"role":"ROLE_USER","text":"go"}},{"index":1,"activity":{"steps":[{"summary":"swift test","command":{"command":"swift test","description":"Run tests"}}]}},{"index":2,"message":{"role":"ROLE_ASSISTANT","text":"done"}}],"total":3}"#)
        })
        await detail.synchronize()
        let activity=try XCTUnwrap(ToolActivity(entry))
        XCTAssertEqual(detail.transcript.timeline.items.map(\.content),[.user("go",[]),.toolActivity(activity),.assistant("done")])
        XCTAssertEqual(activity.steps,[.command(.init(command:"swift test",description:"Run tests",failed:false))])
    }

    func testDetailShowsCodexQuestionsAsQuestions() async throws {
        let session=try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"codex","session_id":"s","title":"task","cwd":"/tmp","status":"idle","kind":"history"}"#)))
        let detail=CatalogConversation(session:session,send:detailSend{_ in
            try Self.page(#"{"messages":[{"index":0,"message":{"role":"ROLE_USER","text":"ask"}},{"index":1,"message":{"role":"ROLE_ASSISTANT","text":"Q?\n- A\n- B","questions":{"id":"call_1","items":[{"title":"Q?","options":["A","B"]}]}}},{"index":2,"message":{"role":"ROLE_ASSISTANT","text":"asked","questions":{"id":"call_2","items":[]}}}],"total":3}"#)
        })
        await detail.synchronize()
        let questions=ConversationQuestions(id:"call_1",items:[.init(title:"Q?",options:["A","B"])],text:"Q?\n- A\n- B")
        // Questions with none to ask are a plain reply.
        XCTAssertEqual(detail.transcript.timeline.items.map(\.content),[.user("ask",[]),.questions(questions),.assistant("asked")])
    }
    func testDetailShowsTheMarkersAndAnswersTheHostRead() async throws {
        let session=try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"codex","session_id":"s","title":"task","cwd":"/tmp","status":"idle","kind":"history"}"#)))
        let detail=CatalogConversation(session:session,send:detailSend{_ in
            try Self.page(#"{"messages":[{"index":0,"message":{"role":"ROLE_USER","text":"/clear","notice":{"command":{"name":"/clear","args":""}}}},{"index":1,"message":{"role":"ROLE_USER","text":"raw","answers":{"items":[{"question_id":"call_1","index":0,"question":"Q?","answer":"A"}]}}},{"index":2,"message":{"role":"ROLE_USER","text":"ask"}}],"total":3}"#)
        })
        await detail.synchronize()
        let answers=ConversationAnswers(answers:[.init(questionID:"call_1",index:0,question:"Q?",answer:"A")])
        XCTAssertEqual(detail.transcript.timeline.items.map(\.content),[.marker(.command(name:"/clear",args:"")),.answers(answers),.user("ask",[])])
    }
    /// An entry with nothing this build can show (no step it knows, no summary, an item kind
    /// it does not know) shows nothing, not an empty bubble.
    func testUnreadableActivityEntryIsSkipped() async throws {
        let session=try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"codex","session_id":"s","title":"task","cwd":"/tmp","status":"idle","kind":"owned","activity":true}"#)))
        let detail=CatalogConversation(session:session,send:detailSend{_ in
            try Self.page(#"{"messages":[{"index":0,"message":{"role":"ROLE_USER","text":"go"}},{"index":1,"activity":{"steps":[{}]}},{"index":2},{"index":3,"message":{"role":"ROLE_ASSISTANT","text":"done"}}],"total":4}"#)
        })
        await detail.synchronize()
        XCTAssertEqual(detail.transcript.timeline.items.map(\.content),[.user("go",[]),.assistant("done")])
    }

    /// What a newer Host sends that this build does not know shows as the text or summary
    /// it comes with, never as a blank entry.
    func testUnknownKindsShowTheirTextOrSummary() async throws {
        let session=try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"codex","session_id":"s","title":"task","cwd":"/tmp","status":"idle","kind":"owned"}"#)))
        let detail=CatalogConversation(session:session,send:detailSend{_ in
            // A step of an unknown kind, a role this build does not know, and a notice of an
            // unknown kind on a user turn.
            try Self.page(#"{"messages":[{"index":0,"activity":{"steps":[{"summary":"已移动 a.swift"}]}},{"index":1,"message":{"role":7,"text":"from a new role"}},{"index":2,"message":{"role":"ROLE_USER","text":"/later","notice":{}}}],"total":3}"#)
        })
        await detail.synchronize()
        XCTAssertEqual(detail.transcript.timeline.items.map(\.content),
                       [.toolActivity(ToolActivity(steps:[.other("已移动 a.swift")])),.assistant("from a new role"),.user("/later",[])])
    }
    func testDiskCacheRestoresPagesWithoutNetworkAndSurvivesRefreshFailure() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appendingPathComponent("host-a.json")
        let cache = CatalogCache(url: url)
        let store = CatalogSessions(cache: cache, send: catalogSend { _ in
            try CatalogFixture.sessions(#"{"sessions":[{"provider":"PROVIDER_CODEX","session_id":"cached","cwd":"/project"}],"next":50}"#)
        })
        await store.refresh()
        let restored = CatalogSessions(cache: CatalogCache(url: url), send: { _ in throw BridgeFailure.disconnected })
        XCTAssertTrue(restored.loaded)
        XCTAssertTrue(restored.canLoadMore)
        XCTAssertEqual(restored.sessions.map(\.sessionID), ["cached"])
        await restored.refresh()
        XCTAssertEqual(restored.sessions.map(\.sessionID), ["cached"])
        XCTAssertNotNil(restored.error)
        let other = CatalogSessions(cache: CatalogCache(url: folder.appendingPathComponent("host-b.json")), send: { _ in throw BridgeFailure.disconnected })
        XCTAssertFalse(other.loaded)
        cache.clear()
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
        XCTAssertFalse(CatalogSessions(cache: cache, send: { _ in throw BridgeFailure.disconnected }).loaded)
    }

    /// A cache an earlier build wrote is dropped, not misread: the lists are read again.
    func testStaleCacheFormatIsDropped() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let url = folder.appendingPathComponent("old.json")
        // As the build before protobuf wrote it: no version, project times in seconds, detail
        // pages in JSON.
        let old = #"{"sessions":[{"provider":"codex","sessionID":"old","title":"Old","workspace":"/a/x","hasWorkspace":true,"status":"done","kind":"history"}],"projects":[{"id":"/a/x","workspace":"/a/x","name":"x","total":1,"updated":1700000000,"sessions":[],"temporary":false,"gone":false}],"next":null,"pages":1,"details":{"codex:old":{"messages":[]}},"recent":["codex:old"]}"#
        // Version 2 kept detail pages as JSON.
        let versioned = { (version: Int) in old.replacingOccurrences(of: #"{"sessions""#, with: #"{"version":\#(version),"sessions""#) }
        for stale in [old, versioned(1), versioned(2)] {
            try Data(stale.utf8).write(to: url)
            var reads: [String] = []
            let projects = CatalogProjects(cache: CatalogCache(url: url), send: catalogSend { read in
                reads.append(read.name)
                return try CatalogFixture.projects(#"{"projects":[{"id":"/a/y","workspace":"/a/y","name":"y","total":0,"updated_ms":"1700000000000"}]}"#)
            })
            XCTAssertFalse(projects.loaded)
            XCTAssertTrue(projects.projects.isEmpty)
            XCTAssertFalse(CatalogSessions(cache: CatalogCache(url: url), send: { _ in throw BridgeFailure.disconnected }).loaded)
            XCTAssertNil(CatalogConversation(session: try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"codex","session_id":"old","cwd":"/a/x"}"#))),
                                             cache: CatalogCache(url: url), send: { _ in throw BridgeFailure.disconnected }).transcript.timeline.items.first)
            await projects.refresh()
            XCTAssertEqual(reads, ["projects"])
            XCTAssertEqual(projects.projects.map(\.id), ["/a/y"])
            // What it saves is read back by the next launch.
            let restored = CatalogProjects(cache: CatalogCache(url: url), send: { _ in throw BridgeFailure.disconnected })
            XCTAssertTrue(restored.loaded)
            XCTAssertEqual(restored.projects.map(\.id), ["/a/y"])
            XCTAssertEqual(restored.projects.first?.updated, 1_700_000_000_000)
        }
    }

    func testDetailCacheRestoresBeforeRequestAndClearRemovesHistory() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appendingPathComponent("details.json")
        let cache = CatalogCache(url: url)
        let session = try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"codex","session_id":"s","cwd":"/project"}"#)))
        let detail = CatalogConversation(session: session, cache: cache, send: detailSend { _ in
            try Self.page(#"{"messages":[{"index":3,"message":{"role":"ROLE_ASSISTANT","text":"cached reply"}}],"messages_start":3,"messages_from":3,"before":3,"total":4}"#)
        })
        await detail.synchronize()
        let restored = CatalogConversation(session: session, cache: CatalogCache(url: url), send: { _ in throw BridgeFailure.disconnected })
        XCTAssertEqual(restored.transcript.timeline.items.map(\.content), [.assistant("cached reply")])
        XCTAssertTrue(restored.canLoadEarlier)
        await restored.synchronize()
        XCTAssertEqual(restored.transcript.timeline.items.map(\.content), [.assistant("cached reply")])
        cache.clear()
        let empty = CatalogConversation(session: session, cache: cache, send: { _ in throw BridgeFailure.disconnected })
        XCTAssertTrue(empty.transcript.timeline.items.isEmpty)
        XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
    }

    func testInvalidNextPageDoesNotDiscardLoadedContent() async throws {
        var invalid = false
        let store = CatalogSessions(send: catalogSend { read in
            if read.offset == 0 {
                return try CatalogFixture.sessions(#"{"sessions":[{"provider":"PROVIDER_CODEX","session_id":"valid","cwd":"/project"}],"next":1}"#)
            }
            invalid = true
            return try CatalogFixture.sessions(#"{"sessions":[],"next":1}"#)
        })
        await store.refresh()
        await store.loadMore()
        XCTAssertTrue(invalid)
        XCTAssertNotNil(store.error)
        XCTAssertEqual(store.sessions.map(\.sessionID), ["valid"])
        XCTAssertTrue(store.canLoadMore)
    }

    func testRefreshFailureOnSecondPageKeepsEntireLoadedWindow() async throws {
        var fail = false
        let store = CatalogSessions(send: catalogSend { read in
            if read.offset == 0 {
                return try CatalogFixture.sessions(#"{"sessions":[{"provider":"PROVIDER_CODEX","session_id":"one","cwd":"/project"}],"next":1}"#)
            }
            if fail { throw BridgeFailure.disconnected }
            return try CatalogFixture.sessions(#"{"sessions":[{"provider":"PROVIDER_CODEX","session_id":"two","cwd":"/project"}]}"#)
        })
        await store.refresh(); await store.loadMore()
        fail = true
        await store.refresh()
        XCTAssertEqual(store.sessions.map(\.sessionID), ["one", "two"])
        XCTAssertFalse(store.canLoadMore)
        XCTAssertNotNil(store.error)
    }

    func testTransientDetailFailureCanRetryWhileUnavailableWaitsForManualRetry() async throws {
        var calls = 0
        let session = try XCTUnwrap(CatalogSession(Self.value(#"{"provider":"codex","session_id":"s","cwd":"/project"}"#)))
        let detail = CatalogConversation(session: session, send: detailSend { _ in
            calls += 1
            if calls == 1 { throw BridgeFailure.host("busy") }
            if calls == 3 { throw BridgeFailure.host("unavailable") }
            return try Self.page(#"{"messages":[{"index":0,"message":{"role":"ROLE_ASSISTANT","text":"recovered"}}]}"#)
        })
        await detail.synchronize()
        XCTAssertTrue(detail.retryAutomatically)
        await detail.refreshChanges()
        XCTAssertNil(detail.error)
        XCTAssertEqual(detail.transcript.timeline.items.map(\.content), [.assistant("recovered")])
        await detail.refreshChanges()
        XCTAssertFalse(detail.retryAutomatically)
        XCTAssertEqual(detail.transcript.timeline.items.map(\.content), [.assistant("recovered")])
    }

    private static func value(_ text:String)throws->JSONValue {try JSONDecoder().decode(JSONValue.self,from:Data(text.utf8))}
    private static func page(_ text:String)throws->Meerkat_V1_DetailResult {try CatalogFixture.detail(text)}
}

final class CatalogTitleTests: XCTestCase {
    func testMissingCodexMetadataUsesIdentifiableTitleAndExplicitMissingDirectory() throws {
        let value=try JSONDecoder().decode(JSONValue.self,from:Data(#"{"provider":"codex","session_id":"abcdef12-3456","title":"   ","cwd":""}"#.utf8))
        let session=try XCTUnwrap(CatalogSession(value))
        XCTAssertEqual(session.title,"Codex · abcdef12")
        XCTAssertEqual(session.workspace,"未提供工作目录")
    }
}

@MainActor
final class CatalogProjectTests: XCTestCase {
    func testProjectDecodesGoneAndEmptyProjects() throws {
        let project = try XCTUnwrap(CatalogProject(CatalogFixture.project(#"{"id":"/a/idle","workspace":"/a/idle","name":"idle","total":0,"gone":true,"agents":["PROVIDER_CODEX","PROVIDER_UNSPECIFIED"]}"#)))
        XCTAssertTrue(project.isGone)
        XCTAssertEqual(project.total, 0)
        XCTAssertTrue(project.sessions.isEmpty)
        XCTAssertNil(project.next)
        XCTAssertEqual(project.agents, ["codex"])
        XCTAssertNil(CatalogProject(try CatalogFixture.project(#"{"id":"","workspace":"/a"}"#)))
        XCTAssertNil(CatalogProject(try CatalogFixture.project(#"{"id":"/a","workspace":""}"#)))
    }
    func testGoneSurvivesTheCache() throws {
        let gone = try XCTUnwrap(CatalogProject(CatalogFixture.project(#"{"id":"/a/idle","workspace":"/a/idle","name":"idle","total":0,"gone":true}"#)))
        let decoded = try JSONDecoder().decode(CatalogProject.self, from: JSONEncoder().encode(gone))
        XCTAssertTrue(decoded.isGone)
        XCTAssertEqual(decoded, gone)
    }
    func testProjectsWithoutActivitySortByName() async throws {
        let store = CatalogProjects(send: catalogSend { _ in
            try CatalogFixture.projects(#"{"projects":[{"id":"/a/zeta","workspace":"/a/zeta","name":"zeta","total":0},{"id":"/z/alpha","workspace":"/z/alpha","name":"alpha","total":0}],"no_projects":false}"#)
        })
        await store.refresh()
        XCTAssertEqual(store.projects.map(\.name), ["alpha", "zeta"])
    }
    func testNoProjectsFlagIsKept() async throws {
        let store = CatalogProjects(send: catalogSend { _ in
            try CatalogFixture.projects(#"{"projects":[],"no_projects":true}"#)
        })
        XCTAssertFalse(store.noProjects)
        await store.refresh()
        XCTAssertTrue(store.noProjects)
    }
    func testEveryProjectGetsFirstPageAndLoadsItsOwnNextPage() async throws {
        var requests: [String] = []
        let store = CatalogProjects(send: catalogSend { read in
            requests.append(read.name)
            guard case let .projectSessions(page) = read else {
                return try CatalogFixture.projects(#"{"projects":[{"id":"/main","workspace":"/main","total":2,"sessions":[{"provider":"PROVIDER_CODEX","session_id":"main-1","cwd":"/main"}],"next":1},{"id":"/other","workspace":"/other","total":1,"sessions":[{"provider":"PROVIDER_CLAUDE","session_id":"other-1","cwd":"/other"}]}]}"#)
            }
            XCTAssertEqual(page.project, "/main")
            XCTAssertEqual(page.offset, 1)
            XCTAssertEqual(page.limit, 5)
            return try CatalogFixture.projectSessions(#"{"sessions":[{"provider":"PROVIDER_CODEX","session_id":"tree-2","cwd":"/home/.codex/worktrees/abc/main"}],"total":2}"#)
        })
        await store.refresh()
        XCTAssertEqual(store.projects.count, 2)
        XCTAssertTrue(store.projects.allSatisfy { !$0.sessions.isEmpty })
        await store.loadMore(project: "/main")
        XCTAssertEqual(requests, ["projects", "project_sessions"])
        XCTAssertEqual(store.projects[0].sessions.map(\.sessionID), ["main-1", "tree-2"])
        XCTAssertEqual(store.projects[1].sessions.map(\.sessionID), ["other-1"])
        XCTAssertNil(store.projects[0].next)
    }
    func testRefreshPreservesLoadedWindowsAndProjectOrder() async throws {
        var refreshes = 0
        var pages: [[UInt64]] = []
        let store = CatalogProjects(send: catalogSend { read in
            guard case let .projectSessions(page) = read else {
                refreshes += 1
                let main = #"{"id":"/main","workspace":"/main","total":2,"sessions":[{"provider":"PROVIDER_CODEX","session_id":"one","cwd":"/main"}],"next":1}"#
                let other = #"{"id":"/other","workspace":"/other","total":0}"#
                return try CatalogFixture.projects("{\"projects\":[" + (refreshes == 1 ? main + "," + other : other + "," + main) + "]}")
            }
            pages.append([page.offset, UInt64(page.limit)])
            return try CatalogFixture.projectSessions(#"{"sessions":[{"provider":"PROVIDER_CODEX","session_id":"two","cwd":"/main"}],"total":2}"#)
        })
        await store.refresh(); await store.loadMore(project: "/main")
        await store.refresh()
        XCTAssertEqual(store.projects.map(\.id), ["/main", "/other"])
        XCTAssertEqual(store.projects[0].sessions.map(\.sessionID), ["one", "two"])
        XCTAssertEqual(pages, [[1, 5], [1, 1]], "refresh refills the opened window in one read")
    }
    func testLoadMoreDuringRefreshRunsOnceRefreshEnds() async throws {
        var requests: [String] = []
        var hold: CheckedContinuation<Void, Never>?
        let store = CatalogProjects(send: catalogSend { read in
            requests.append(read.name)
            if case .projects = read {
                if requests.count == 2 { await withCheckedContinuation { hold = $0 } }
                return try CatalogFixture.projects(#"{"projects":[{"id":"/main","workspace":"/main","total":2,"sessions":[{"provider":"PROVIDER_CODEX","session_id":"one","cwd":"/main"}],"next":1}]}"#)
            }
            return try CatalogFixture.projectSessions(#"{"sessions":[{"provider":"PROVIDER_CODEX","session_id":"two","cwd":"/main"}],"total":2}"#)
        })
        await store.refresh()
        let refresh = Task { await store.refresh() }
        await eventually { hold != nil }
        let more = Task { await store.loadMore(project: "/main") }
        await Task.yield()
        hold?.resume()
        await refresh.value; await more.value
        XCTAssertEqual(requests, ["projects", "projects", "project_sessions"])
        XCTAssertEqual(store.projects[0].sessions.map(\.sessionID), ["one", "two"])
    }
    func testProjectsFollowHostCursorPastOneHundredPages() async throws {
        var offsets: [UInt64] = []
        let store = CatalogProjects(send: catalogSend { read in
            let offset = read.offset
            offsets.append(offset)
            let next = offset < 300 ? ",\"next\":\(offset + 3)" : ""
            return try CatalogFixture.projects(#"{"projects":[{"id":"/p\#(offset)","workspace":"/p\#(offset)","total":0}]"# + next + "}")
        })
        await store.refresh()
        XCTAssertNil(store.error)
        XCTAssertEqual(store.projects.count, 101)
        XCTAssertEqual(offsets, Array(stride(from: UInt64(0), through: 300, by: 3)))
    }
    func testDuplicateProjectAcrossPagesDoesNotReplaceCachedProjects() async throws {
        var duplicatePages = false
        let store = CatalogProjects(send: catalogSend { read in
            let more = duplicatePages && read.offset == 0 ? ",\"next\":1" : ""
            return try CatalogFixture.projects(#"{"projects":[{"id":"/main","workspace":"/main","total":0}]"# + more + "}")
        })
        await store.refresh()
        duplicatePages = true
        await store.refresh()
        XCTAssertNotNil(store.error)
        XCTAssertEqual(store.projects.map(\.id), ["/main"])
    }
    func testProjectCacheRestoresAndFailedNextPageKeepsOtherProjects() async throws {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        let url = folder.appendingPathComponent("projects.json")
        let store = CatalogProjects(cache: CatalogCache(url: url), send: catalogSend { _ in
            try CatalogFixture.projects(#"{"projects":[{"id":"/main","workspace":"/main","total":9,"sessions":[{"provider":"PROVIDER_CODEX","session_id":"one","cwd":"/main"}],"next":5}]}"#)
        })
        await store.refresh()
        let restored = CatalogProjects(cache: CatalogCache(url: url), send: { _ in throw BridgeFailure.disconnected })
        XCTAssertTrue(restored.loaded)
        XCTAssertEqual(restored.projects.first?.sessions.first?.sessionID, "one")
        await restored.loadMore(project: "/main")
        XCTAssertNotNil(restored.projectErrors["/main"])
        XCTAssertEqual(restored.projects.first?.sessions.count, 1)
        XCTAssertEqual(restored.projects.first?.next, 5)
        await restored.refresh()
        XCTAssertEqual(restored.projects.first?.sessions.count, 1)
    }
}

extension CatalogTests {
    func testCachedProjectPagesAreScopedToTheEffectiveSourceFilter() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let url = directory.appendingPathComponent("host.json")
        let unfilteredCache = CatalogCache(url: url)
        let unfiltered = CatalogProjects(cache: unfilteredCache, send: catalogSend { _ in
            try CatalogFixture.projects(#"{"projects":[{"id":"/external","workspace":"/external","total":1}]}"#)
        })
        await unfiltered.refresh()
        let filteredCache = unfilteredCache.scoped(to: [.claudeOfficial])
        let filtered = CatalogProjects(cache: filteredCache, sourceFilter: [.claudeOfficial], send: catalogSend { _ in
            try CatalogFixture.projects(#"{"projects":[{"id":"/owned","workspace":"/owned","total":1}]}"#)
        })
        XCTAssertTrue(filtered.projects.isEmpty)
        await filtered.refresh()

        let reloaded = CatalogCache(url: url)
        let offline: BridgeSendHandler = { _ in throw BridgeFailure.disconnected }
        XCTAssertEqual(CatalogProjects(cache: reloaded, send: offline).projects.map(\.id), ["/external"])
        XCTAssertEqual(CatalogProjects(cache: reloaded.scoped(to: [.claudeOfficial]), send: offline).projects.map(\.id), ["/owned"])
        reloaded.clearAllFilters()
        XCTAssertTrue(CatalogProjects(cache: CatalogCache(url: url).scoped(to: [.claudeOfficial]), send: offline).projects.isEmpty)
    }

    func testSourceFilterTravelsWithCatalogReadsAndSubscriptions() async throws {
        let filter: SessionSourceFilter = [.claudeOfficial, .codexThirdParty]
        let store = CatalogProjects(sourceFilter: filter, send: { kind in
            guard case let .catalog(read) = kind else { throw BridgeFailure.host("unsupported") }
            XCTAssertTrue(read.hasSourceFilter)
            XCTAssertTrue(read.sourceFilter.hideClaudeOfficial)
            XCTAssertTrue(read.sourceFilter.hideCodexThirdParty)
            XCTAssertFalse(read.sourceFilter.hideClaudeThirdParty)
            XCTAssertFalse(read.sourceFilter.hideCodexOfficial)
            return .catalog(.with { $0.projects = .init() })
        })
        await store.refresh()
        XCTAssertTrue(store.loaded)

        let subscription = UpdateScope.catalog(sourceFilter: filter).wire.catalog
        XCTAssertEqual(subscription.sourceFilter, filter.wire)
        let conversation = UpdateScope.conversation(provider: "codex", sessionID: "id", sourceFilter: filter)
        XCTAssertEqual(conversation.wire.conversation.sourceFilter, filter.wire)

        var pb = try CatalogFixture.session(#"{"provider":"PROVIDER_CODEX","session_id":"s-src","cwd":"/tmp"}"#)
        pb.source = .with {
            $0.category = .thirdParty
            $0.rawValue = "tern"
            $0.displayName = "Tern"
        }
        let decoded = try XCTUnwrap(CatalogSession(pb))
        XCTAssertEqual(decoded.source, SessionSourceInfo(category: .thirdParty, rawValue: "tern", displayName: "Tern"))
    }
}
