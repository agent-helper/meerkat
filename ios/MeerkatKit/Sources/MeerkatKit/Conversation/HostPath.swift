/// Paths belong to the remote Host, whose separators may differ from iOS.
/// Only derive a display label here; keep the original path for identity and requests.
public enum HostPath {
    public static func lastComponent(of path: String) -> String? {
        path.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init)
    }
}
