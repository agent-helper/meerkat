import XCTest
@testable import MeerkatKit

final class CatalogProjectFilterTests: XCTestCase {
    func testSelectionUsesCanonicalIDAndPreservesPagination() throws {
        let projects = try [project(id: "a", path: "/work/app"), project(id: "b", path: "/other/app")]
        let result = CatalogProject.filtered(projects, selectedID: "b", query: "")
        XCTAssertEqual(result.map(\.id), ["b"])
        XCTAssertEqual(result.first?.total, 8)
        XCTAssertEqual(result.first?.next, 5)
        XCTAssertEqual(projects.count, 2)
    }

    func testSearchIsIntersectedWithSelectedProject() throws {
        let projects = try [project(id: "a", path: "/work/app"), project(id: "b", path: "/other/app")]
        XCTAssertEqual(CatalogProject.filtered(projects, selectedID: "a", query: "OTHER").count, 0)
        XCTAssertEqual(CatalogProject.filtered(projects, selectedID: "a", query: "WORK").map(\.id), ["a"])
        XCTAssertEqual(CatalogProject.filtered(projects, selectedID: nil, query: "app").map(\.id), ["a", "b"])
        XCTAssertTrue(CatalogProject.filtered(projects, selectedID: "removed", query: "").isEmpty)
    }

    private func project(id: String, path: String) throws -> CatalogProject {
        var value = Meerkat_V1_Project()
        value.id = id; value.workspace = path; value.total = 8; value.next = 5
        return try XCTUnwrap(CatalogProject(value))
    }
}
