import Foundation
import XCTest
@testable import MeerkatKit

@MainActor
final class HostProjectNameTests: XCTestCase {
    func testHostNameAndMergedSessionsAreUsedVerbatim() async throws {
        let value = try CatalogFixture.projects(#"{"projects":[{"id":"D:\\Projects\\app","name":"Projects/app","workspace":"D:\\Projects\\app","total":2,"sessions":[{"provider":"PROVIDER_CODEX","session_id":"main","cwd":"D:\\Projects\\app"},{"provider":"PROVIDER_CODEX","session_id":"worktree","cwd":"D:\\Users\\lee\\.codex\\worktrees\\abc\\app"}]}]}"#)
        let store = CatalogProjects(send: catalogSend { _ in value })
        await store.refresh()
        XCTAssertNil(store.error)
        XCTAssertEqual(store.projects.count, 1)
        let project = try XCTUnwrap(store.projects.first)
        XCTAssertEqual(project.name, "Projects/app")
        XCTAssertEqual(project.id, #"D:\Projects\app"#)
        XCTAssertEqual(project.sessions.map(\.sessionID), ["main", "worktree"])
        XCTAssertEqual(CatalogProject.filtered(store.projects, selectedID: nil, query: "Projects/app").count, 1)
        let cached = try JSONDecoder().decode(CatalogProject.self, from: JSONEncoder().encode(project))
        XCTAssertEqual(cached.name, project.name)
    }

    func testTemporarySessionsHaveTheirOwnFilterableGroup() async throws {
        let value = try CatalogFixture.projects(#"{"projects":[{"id":"meerkat:temporary","name":"Temporary conversations","workspace":"","temporary":true,"agents":["PROVIDER_CLAUDE","PROVIDER_CODEX"],"total":1,"sessions":[{"provider":"PROVIDER_CLAUDE","session_id":"scratch","cwd":"/tmp/scratch","temporary":true}]}]}"#)
        let store = CatalogProjects(send: catalogSend { _ in value })
        await store.refresh()
        let project = try XCTUnwrap(store.projects.first)
        XCTAssertTrue(project.isTemporary)
        XCTAssertEqual(project.id, CatalogProject.temporaryID)
        XCTAssertEqual(project.name, "临时会话")
        XCTAssertEqual(project.agents, ["claude", "codex"])
        XCTAssertEqual(CatalogProject.filtered(store.projects, selectedID: project.id, query: "").map(\.id), [project.id])
    }

    func testSessionNamesItsProjectAsTheListDoes() throws {
        func session(_ json: String) throws -> CatalogSession {
            try XCTUnwrap(CatalogSession(CatalogFixture.session(json)))
        }
        XCTAssertEqual(try session(#"{"provider":"PROVIDER_CODEX","session_id":"worktree","cwd":"D:\\Users\\lee\\.codex\\worktrees\\abc\\app","project_id":"D:\\Projects\\app","project_name":"Projects/app"}"#).projectLabel, "Projects/app")
        XCTAssertEqual(try session(#"{"provider":"PROVIDER_CLAUDE","session_id":"old","cwd":"D:\\Projects\\app"}"#).projectLabel, "app")
        XCTAssertEqual(try session(#"{"provider":"PROVIDER_CLAUDE","session_id":"scratch","cwd":"/tmp/scratch","temporary":true}"#).projectLabel, "临时会话")
    }

    func testProjectWithoutANameKeepsRawWorkspaceWithoutDerivingAName() throws {
        let project = try XCTUnwrap(CatalogProject(CatalogFixture.project(#"{"id":"D:\\Projects\\app","workspace":"D:\\Projects\\app","total":0}"#)))
        XCTAssertEqual(project.name, project.workspace)
        let cached = try JSONDecoder().decode(CatalogProject.self, from: JSONEncoder().encode(project))
        XCTAssertEqual(cached.name, project.workspace)
    }
}
