// Project build artifacts for Dev Junk.
//
// Adapted from Purge (https://github.com/jithin-sabu/purge-app, commit 7ef6695):
// purge/Models/ProjectArtifactCatalog.swift, purge/Models/ProjectModels.swift,
// purge/Services/ProjectActivityPolicy.swift, purge/Services/DevScanner.swift and
// purge/Services/GitStatusChecker.swift. Copyright (c) 2026 Jithin Sabu. MIT License;
// the full notice ships in ThirdPartyNotices.txt.
//
// Changes for the App Store build: the walk stays inside one folder the user chose
// (no implicit home traversal), folders are sized by enumeration instead of `du`,
// processes are listed with sysctl (`proc_listallpids` is denied in the sandbox),
// git metadata above the chosen folder is never read, and links are never followed.
// Nothing here deletes anything; it only proposes folders for review.

import Darwin
import Foundation

// MARK: - Catalog (Purge, unchanged rules)

enum ProjectType: String, Hashable, Sendable, CaseIterable {
    case node, rust, flutter, xcode, python, androidGradle, elixir, swiftPackage, maven, gradleJVM
    case sbt, dotnet, composer, bundler, haskellStack, haskellCabal, zig, ocamlDune, cmake
    case terraform, godot, unity, unreal

    /// Technology names, shown as written in every language.
    var displayName: String {
        switch self {
        case .node: return "Node"
        case .rust: return "Rust"
        case .flutter: return "Flutter"
        case .xcode: return "Xcode"
        case .python: return "Python"
        case .androidGradle: return "Android"
        case .elixir: return "Elixir"
        case .swiftPackage: return "Swift Package"
        case .maven: return "Maven"
        case .gradleJVM: return "Gradle"
        case .sbt: return "sbt"
        case .dotnet: return ".NET"
        case .composer: return "PHP"
        case .bundler: return "Ruby"
        case .haskellStack: return "Haskell (Stack)"
        case .haskellCabal: return "Haskell (Cabal)"
        case .zig: return "Zig"
        case .ocamlDune: return "OCaml"
        case .cmake: return "CMake"
        case .terraform: return "Terraform"
        case .godot: return "Godot"
        case .unity: return "Unity"
        case .unreal: return "Unreal"
        }
    }
}

enum DeletableArtifactKind: String, Hashable, Sendable, CaseIterable {
    case nodeModules = "node_modules", venv, dotGradle = ".gradle", target, pods = "Pods"
    case dartTool = ".dart_tool", flutterBuild = "flutter-build", elixirBuild = "_build"
    case elixirDeps = "deps", nextBuild = ".next", nuxtBuild = ".nuxt", nuxtOutput = ".output"
    case svelteKitBuild = ".svelte-kit", astroBuild = ".astro", angularCache = ".angular"
    case turboCache = ".turbo", parcelCache = ".parcel-cache", viteCache = ".vite"
    case pytestCache = ".pytest_cache", mypyCache = ".mypy_cache", ruffCache = ".ruff_cache"
    case toxEnvironments = ".tox", swiftPMBuild = ".build", mavenTarget = "maven-target"
    case gradleBuild = "gradle-build", sbtTarget = "sbt-target", dotnetBin = "bin", dotnetObj = "obj"
    case composerVendor = "vendor", bundlerVendor = "bundler-vendor", stackWork = ".stack-work"
    case cabalDist = "dist-newstyle", zigCache = "zig-cache", zigOut = "zig-out"
    case duneBuild = "dune-build", cmakeBuild = "cmake-build", terraformPlugins = ".terraform"
    case godotCache = ".godot", unityLibrary = "unity-library", unityTemp = "unity-temp"
    case unrealIntermediate = "unreal-intermediate", unrealDerivedData = "unreal-derived-data"
}

/// Purge's "Safe to Clean" and "Check First". Neither is ever preselected here.
enum ProjectArtifactSafety: Hashable, Sendable {
    case safe
    case checkFirst
}

/// How a removed artifact is brought back.
enum ReinstallInstruction: Hashable, Sendable {
    /// Shell command run from the project root. `{root}` is substituted with the path.
    case command(String)
    /// Plain-English steps, for ecosystems with no single reliable command.
    case guidance(String)
    /// npm/pnpm/yarn, chosen by which lockfile is present.
    case nodePackageManager
    /// `pod install`, run from wherever the Podfile actually lives.
    case cocoaPods
    case none
}

/// One removable folder belonging to one kind of project. A rule only ever proposes a
/// path; it cannot widen what may be removed.
struct ProjectArtifactRule: Hashable, Sendable {
    let kind: DeletableArtifactKind
    let projectType: ProjectType
    /// Folder to remove, relative to the project root (may contain a subdirectory).
    let folder: String
    /// Any one of these, relative to the project root, must exist for the rule to fire.
    let rootMarkers: [String]
    /// File extensions that identify the project when no fixed filename does.
    let rootMarkerExtensions: [String]
    let lockfiles: [String]
    let rebuildMarkers: [String]
    /// Filenames that, found inside the artifact folder, disqualify it entirely.
    let refuseWhenPresent: [String]
    let reinstall: ReinstallInstruction
    let level: ProjectArtifactSafety

    init(
        kind: DeletableArtifactKind,
        projectType: ProjectType,
        folder: String,
        rootMarkers: [String],
        rootMarkerExtensions: [String] = [],
        lockfiles: [String] = [],
        rebuildMarkers: [String] = [],
        refuseWhenPresent: [String] = [],
        reinstall: ReinstallInstruction,
        level: ProjectArtifactSafety = .safe
    ) {
        self.kind = kind
        self.projectType = projectType
        self.folder = folder
        self.rootMarkers = rootMarkers
        self.rootMarkerExtensions = rootMarkerExtensions
        self.lockfiles = lockfiles
        self.rebuildMarkers = rebuildMarkers
        self.refuseWhenPresent = refuseWhenPresent
        self.reinstall = reinstall
        self.level = level
    }

    /// Whether `root` really is a project this rule applies to.
    func matchesRoot(_ root: URL) -> Bool {
        let fm = FileManager.default
        if rootMarkers.contains(where: { fm.fileExists(atPath: root.appendingPathComponent($0).path) }) {
            return true
        }
        guard !rootMarkerExtensions.isEmpty,
              let children = try? fm.contentsOfDirectory(
                at: root, includingPropertiesForKeys: nil,
                options: [.skipsHiddenFiles, .skipsSubdirectoryDescendants]
              ) else { return false }
        let wanted = Set(rootMarkerExtensions.map { $0.lowercased() })
        return children.contains { wanted.contains($0.pathExtension.lowercased()) }
    }

    /// Whether this folder holds something that must not be thrown away.
    func refusesArtifact(at url: URL) -> Bool {
        refuseWhenPresent.contains { FileManager.default.fileExists(atPath: url.appendingPathComponent($0).path) }
    }

    func reinstallCommand(root: URL) -> String? {
        switch reinstall {
        case .command(let template):
            return template.replacingOccurrences(of: "{root}", with: root.path)
        case .nodePackageManager:
            let fm = FileManager.default
            let manager = fm.fileExists(atPath: root.appendingPathComponent("pnpm-lock.yaml").path) ? "pnpm"
                : fm.fileExists(atPath: root.appendingPathComponent("yarn.lock").path) ? "yarn" : "npm"
            return "cd \"\(root.path)\" && \(manager) install"
        case .cocoaPods:
            let ios = root.appendingPathComponent("ios", isDirectory: true)
            let podRoot = FileManager.default.fileExists(atPath: ios.appendingPathComponent("Podfile").path) ? ios : root
            return "cd \"\(podRoot.path)\" && pod install"
        case .guidance, .none:
            return nil
        }
    }
}

enum ProjectArtifactCatalog {
    static let rules: [ProjectArtifactRule] = [
        // JavaScript / TypeScript
        .init(kind: .nodeModules, projectType: .node, folder: "node_modules",
              rootMarkers: ["package.json"],
              lockfiles: ["package-lock.json", "npm-shrinkwrap.json", "yarn.lock", "pnpm-lock.yaml"],
              rebuildMarkers: ["package.json"], reinstall: .nodePackageManager),
        .init(kind: .nextBuild, projectType: .node, folder: ".next",
              rootMarkers: ["package.json"], rebuildMarkers: ["package.json"], reinstall: .nodePackageManager),
        .init(kind: .nuxtBuild, projectType: .node, folder: ".nuxt",
              rootMarkers: ["nuxt.config.ts", "nuxt.config.js", "nuxt.config.mjs", "nuxt.config.cjs"],
              rebuildMarkers: ["package.json"], reinstall: .nodePackageManager),
        // `.output` is the loosest folder name in the table, so it is anchored on a Nuxt config.
        .init(kind: .nuxtOutput, projectType: .node, folder: ".output",
              rootMarkers: ["nuxt.config.ts", "nuxt.config.js", "nuxt.config.mjs", "nuxt.config.cjs"],
              rebuildMarkers: ["package.json"], reinstall: .nodePackageManager),
        .init(kind: .svelteKitBuild, projectType: .node, folder: ".svelte-kit",
              rootMarkers: ["package.json"], rebuildMarkers: ["package.json"], reinstall: .nodePackageManager),
        .init(kind: .astroBuild, projectType: .node, folder: ".astro",
              rootMarkers: ["package.json"], rebuildMarkers: ["package.json"], reinstall: .nodePackageManager),
        .init(kind: .angularCache, projectType: .node, folder: ".angular",
              rootMarkers: ["package.json"], rebuildMarkers: ["package.json"], reinstall: .nodePackageManager),
        .init(kind: .turboCache, projectType: .node, folder: ".turbo",
              rootMarkers: ["package.json"], rebuildMarkers: ["package.json"], reinstall: .nodePackageManager),
        .init(kind: .parcelCache, projectType: .node, folder: ".parcel-cache",
              rootMarkers: ["package.json"], rebuildMarkers: ["package.json"], reinstall: .nodePackageManager),
        .init(kind: .viteCache, projectType: .node, folder: "node_modules/.vite",
              rootMarkers: ["package.json"], rebuildMarkers: ["../package.json"], reinstall: .nodePackageManager),
        // Rust
        .init(kind: .target, projectType: .rust, folder: "target",
              rootMarkers: ["Cargo.toml"], rebuildMarkers: ["Cargo.toml"],
              reinstall: .command("cd \"{root}\" && cargo build")),
        // Python
        .init(kind: .venv, projectType: .python, folder: "venv",
              rootMarkers: ["requirements.txt", "pyproject.toml"], rebuildMarkers: ["requirements.txt", "pyproject.toml"],
              reinstall: .guidance("Use your usual steps to recreate the Python environment for this folder.")),
        .init(kind: .venv, projectType: .python, folder: ".venv",
              rootMarkers: ["requirements.txt", "pyproject.toml"], rebuildMarkers: ["requirements.txt", "pyproject.toml"],
              reinstall: .guidance("Use your usual steps to recreate the Python environment for this folder.")),
        .init(kind: .pytestCache, projectType: .python, folder: ".pytest_cache",
              rootMarkers: ["requirements.txt", "pyproject.toml"],
              reinstall: .guidance("Recreated automatically the next time you run your tests.")),
        .init(kind: .mypyCache, projectType: .python, folder: ".mypy_cache",
              rootMarkers: ["requirements.txt", "pyproject.toml"],
              reinstall: .guidance("Recreated automatically the next time you run mypy.")),
        .init(kind: .ruffCache, projectType: .python, folder: ".ruff_cache",
              rootMarkers: ["requirements.txt", "pyproject.toml"],
              reinstall: .guidance("Recreated automatically the next time you run ruff.")),
        .init(kind: .toxEnvironments, projectType: .python, folder: ".tox",
              rootMarkers: ["tox.ini"], reinstall: .command("cd \"{root}\" && tox")),
        // Flutter / Dart
        .init(kind: .dartTool, projectType: .flutter, folder: ".dart_tool",
              rootMarkers: ["pubspec.yaml"], lockfiles: ["pubspec.lock"], rebuildMarkers: ["pubspec.yaml"],
              reinstall: .command("cd \"{root}\" && flutter pub get")),
        .init(kind: .flutterBuild, projectType: .flutter, folder: "build",
              rootMarkers: ["pubspec.yaml"], lockfiles: ["pubspec.lock"], rebuildMarkers: ["pubspec.yaml"],
              reinstall: .command("cd \"{root}\" && flutter pub get")),
        // Android
        .init(kind: .dotGradle, projectType: .androidGradle, folder: ".gradle",
              rootMarkers: ["build.gradle", "build.gradle.kts", "settings.gradle",
                            "settings.gradle.kts", "android/build.gradle", "android/build.gradle.kts"],
              rebuildMarkers: ["build.gradle", "build.gradle.kts", "settings.gradle",
                               "settings.gradle.kts", "android/build.gradle", "android/build.gradle.kts"],
              reinstall: .guidance("Run your usual project build so Android or Java tools fetch what they need again.")),
        // Xcode / CocoaPods
        .init(kind: .pods, projectType: .xcode, folder: "Pods",
              rootMarkers: ["Podfile"], lockfiles: ["Podfile.lock"], reinstall: .cocoaPods),
        .init(kind: .pods, projectType: .xcode, folder: "ios/Pods",
              rootMarkers: ["ios/Podfile"], lockfiles: ["Podfile.lock"], reinstall: .cocoaPods),
        .init(kind: .swiftPMBuild, projectType: .swiftPackage, folder: ".build",
              rootMarkers: ["Package.swift"], rebuildMarkers: ["Package.swift"],
              reinstall: .command("cd \"{root}\" && swift build")),
        // Elixir / Erlang
        .init(kind: .elixirBuild, projectType: .elixir, folder: "_build",
              rootMarkers: ["mix.exs"], rebuildMarkers: ["mix.exs"], reinstall: .command("cd \"{root}\" && mix compile")),
        .init(kind: .elixirDeps, projectType: .elixir, folder: "deps",
              rootMarkers: ["mix.exs"], lockfiles: ["mix.lock"], rebuildMarkers: ["mix.exs"],
              reinstall: .command("cd \"{root}\" && mix deps.get")),
        // JVM
        .init(kind: .mavenTarget, projectType: .maven, folder: "target",
              rootMarkers: ["pom.xml"], rebuildMarkers: ["pom.xml"], reinstall: .command("cd \"{root}\" && mvn package")),
        .init(kind: .gradleBuild, projectType: .gradleJVM, folder: "build",
              rootMarkers: ["build.gradle", "build.gradle.kts"], rebuildMarkers: ["build.gradle", "build.gradle.kts"],
              reinstall: .command("cd \"{root}\" && ./gradlew build")),
        .init(kind: .sbtTarget, projectType: .sbt, folder: "target",
              rootMarkers: ["build.sbt"], rebuildMarkers: ["build.sbt"], reinstall: .command("cd \"{root}\" && sbt compile")),
        .init(kind: .sbtTarget, projectType: .sbt, folder: "project/target",
              rootMarkers: ["build.sbt"], rebuildMarkers: ["../build.sbt"], reinstall: .command("cd \"{root}\" && sbt compile")),
        // .NET
        .init(kind: .dotnetBin, projectType: .dotnet, folder: "bin",
              rootMarkers: [], rootMarkerExtensions: ["csproj", "fsproj", "vbproj", "sln"],
              reinstall: .command("cd \"{root}\" && dotnet build")),
        .init(kind: .dotnetObj, projectType: .dotnet, folder: "obj",
              rootMarkers: [], rootMarkerExtensions: ["csproj", "fsproj", "vbproj", "sln"],
              reinstall: .command("cd \"{root}\" && dotnet build")),
        // PHP / Ruby
        .init(kind: .composerVendor, projectType: .composer, folder: "vendor",
              rootMarkers: ["composer.json"], lockfiles: ["composer.lock"], rebuildMarkers: ["composer.json"],
              reinstall: .command("cd \"{root}\" && composer install")),
        .init(kind: .bundlerVendor, projectType: .bundler, folder: "vendor/bundle",
              rootMarkers: ["Gemfile"], lockfiles: ["../Gemfile.lock"], rebuildMarkers: ["../Gemfile"],
              reinstall: .command("cd \"{root}\" && bundle install")),
        // Haskell
        .init(kind: .stackWork, projectType: .haskellStack, folder: ".stack-work",
              rootMarkers: ["stack.yaml"], rebuildMarkers: ["stack.yaml"], reinstall: .command("cd \"{root}\" && stack build")),
        .init(kind: .cabalDist, projectType: .haskellCabal, folder: "dist-newstyle",
              rootMarkers: [], rootMarkerExtensions: ["cabal"], reinstall: .command("cd \"{root}\" && cabal build")),
        // Zig / OCaml / native
        .init(kind: .zigCache, projectType: .zig, folder: ".zig-cache",
              rootMarkers: ["build.zig"], rebuildMarkers: ["build.zig"], reinstall: .command("cd \"{root}\" && zig build")),
        .init(kind: .zigCache, projectType: .zig, folder: "zig-cache",
              rootMarkers: ["build.zig"], rebuildMarkers: ["build.zig"], reinstall: .command("cd \"{root}\" && zig build")),
        .init(kind: .zigOut, projectType: .zig, folder: "zig-out",
              rootMarkers: ["build.zig"], rebuildMarkers: ["build.zig"], reinstall: .command("cd \"{root}\" && zig build")),
        .init(kind: .duneBuild, projectType: .ocamlDune, folder: "_build",
              rootMarkers: ["dune-project"], rebuildMarkers: ["dune-project"], reinstall: .command("cd \"{root}\" && dune build")),
        .init(kind: .cmakeBuild, projectType: .cmake, folder: "build",
              rootMarkers: ["CMakeLists.txt"], rebuildMarkers: ["CMakeLists.txt"],
              reinstall: .guidance("Re-run your usual CMake configure and build steps.")),
        // Infrastructure / engines. `.terraform` can hold state, so it is Check First and a
        // folder actually holding state is refused outright.
        .init(kind: .terraformPlugins, projectType: .terraform, folder: ".terraform",
              rootMarkers: [], rootMarkerExtensions: ["tf"],
              refuseWhenPresent: ["terraform.tfstate", "terraform.tfstate.backup", "environment"],
              reinstall: .command("cd \"{root}\" && terraform init"), level: .checkFirst),
        .init(kind: .godotCache, projectType: .godot, folder: ".godot",
              rootMarkers: ["project.godot"], rebuildMarkers: ["project.godot"],
              reinstall: .guidance("Rebuilt automatically the next time you open the project in Godot.")),
        // Unity and Unreal rebuild themselves, but a reimport can cost a long time.
        .init(kind: .unityLibrary, projectType: .unity, folder: "Library",
              rootMarkers: ["ProjectSettings/ProjectVersion.txt"], rebuildMarkers: ["ProjectSettings/ProjectVersion.txt"],
              reinstall: .guidance("Unity reimports the project the next time you open it. On a large project this can take a long time."),
              level: .checkFirst),
        .init(kind: .unityTemp, projectType: .unity, folder: "Temp",
              rootMarkers: ["ProjectSettings/ProjectVersion.txt"],
              reinstall: .guidance("Recreated automatically the next time you open the project in Unity."), level: .checkFirst),
        .init(kind: .unrealIntermediate, projectType: .unreal, folder: "Intermediate",
              rootMarkers: [], rootMarkerExtensions: ["uproject"],
              reinstall: .guidance("Regenerated the next time you build the project in Unreal."), level: .checkFirst),
        .init(kind: .unrealDerivedData, projectType: .unreal, folder: "DerivedDataCache",
              rootMarkers: [], rootMarkerExtensions: ["uproject"],
              reinstall: .guidance("Unreal rebuilds this cache on the next build. Expect a long first build, including shader compilation."),
              level: .checkFirst),
    ]

    /// Folder names any rule can propose, used to skip descending into them while walking.
    static let artifactFolderNames: Set<String> = Set(rules.map { URL(fileURLWithPath: $0.folder).lastPathComponent })
}

// MARK: - Results

/// Why a project's otherwise Safe artifacts are offered only as Check First.
enum ProjectCheckFirstReason: Hashable, Sendable {
    /// Worked on within the stale window, listed only because of Show all.
    case usedRecently
    /// The activity walk hit its limit, so recent use could not be ruled out.
    case tooBigToCheck
    /// The size walk hit its limit, so the folder was not fully measured.
    case sizeNotMeasured
}

struct ProjectCacheArtifact: Identifiable, Hashable, Sendable {
    var id: String { path.path }
    let kind: DeletableArtifactKind
    /// The rule's folder, relative to the project root (`node_modules`, `ios/Pods`).
    let folder: String
    let path: URL
    let projectRoot: URL
    let sizeBytes: Int64
    /// The size walk stopped at its limit; the real size is larger.
    let sizeIsLowerBound: Bool
    let lastModified: Date?
    let safety: ProjectArtifactSafety
    let checkFirstReason: ProjectCheckFirstReason?
    let reinstallCommand: String?
}

struct ProjectGroup: Identifiable, Hashable, Sendable {
    var id: String { rootPath.path }
    let displayName: String
    let rootPath: URL
    let inferredTypes: [ProjectType]
    /// Largest first.
    var artifacts: [ProjectCacheArtifact]
    /// When anything in the project last changed (its build folders, git, its files), as far as
    /// the scan needed to look: the period filter uses it without scanning again.
    var lastActivity: Date? = nil

    var totalBytes: Int64 { artifacts.reduce(0) { $0 + $1.sizeBytes } }

    /// The same project with every folder marked Check first, as used recently.
    func markedUsedRecently() -> ProjectGroup {
        var group = self
        group.artifacts = artifacts.map { artifact in
            ProjectCacheArtifact(kind: artifact.kind, folder: artifact.folder, path: artifact.path,
                                 projectRoot: artifact.projectRoot, sizeBytes: artifact.sizeBytes,
                                 sizeIsLowerBound: artifact.sizeIsLowerBound, lastModified: artifact.lastModified,
                                 safety: .checkFirst, checkFirstReason: artifact.checkFirstReason ?? .usedRecently,
                                 reinstallCommand: artifact.reinstallCommand)
        }
        return group
    }
    var lastModified: Date? { artifacts.compactMap(\.lastModified).max() }
    /// The strictest level among its folders, so a closed card never reads Safe while
    /// one of its folders is Check First.
    var safety: ProjectArtifactSafety { artifacts.contains { $0.safety == .checkFirst } ? .checkFirst : .safe }
    var checkFirstReason: ProjectCheckFirstReason? { artifacts.lazy.compactMap(\.checkFirstReason).first }
}

struct DevProjectScanResult: Sendable {
    /// The chosen folder the artifact paths sit under.
    var root: URL?
    var groups: [ProjectGroup] = []
    /// Projects someone is working in right now; their folders are never offered.
    var skippedInUse = 0
    /// Their folder names, for the note that says which ones were skipped.
    var inUseProjects: [String] = []
    /// Projects used within the stale window, hidden unless Show all is on.
    var skippedRecent = 0
    /// A folder with too many entries was not walked, or the walk was stopped.
    var partial = false
    /// False when running processes could not be listed, so "in use" relied on git locks only.
    var processCheckAvailable = true
    var cancelled = false
    /// Orphaned worktrees and editor data for deleted projects, listed to check in Finder only.
    var leftovers: [DevLeftover] = []
    /// Orphaned worktrees Git holds a lock on, so someone is working in them.
    var leftoversInUse = 0
}

// MARK: - Activity (Purge's ProjectActivityPolicy, scoped to the chosen folder)

enum ProjectActivityPolicy {
    /// Working directories of the user's processes, or nil when they could not be listed.
    struct LiveContext: Sendable {
        var workingDirectories: Set<String>?
        static let none = LiveContext(workingDirectories: [])
        static func current() -> LiveContext {
            LiveContext(workingDirectories: ProcessWorkingDirectories.allDirectoriesIfReadable())
        }
    }

    /// Most entries the activity walk reads in one project.
    static let walkEntryLimit = 20_000
    /// Files git rewrites on commit, checkout, fetch and index refresh.
    static let gitActivityFiles = ["index", "HEAD", "logs/HEAD", "FETCH_HEAD", "ORIG_HEAD"]
    static let gitLockFiles = ["index.lock", "HEAD.lock"]

    /// A process is working inside the project, or git holds a lock on it.
    static func isInUse(projectRoot: URL, live: LiveContext, scopeRoot: URL) -> Bool {
        // Case-insensitive, like the default APFS volume.
        let spellings = Set([projectRoot.path, projectRoot.resolvingSymlinksInPath().path].map { $0.lowercased() })
        if let directories = live.workingDirectories,
           directories.contains(where: { directory in
               let directory = directory.lowercased()
               return spellings.contains { directory == $0 || directory.hasPrefix($0 + "/") }
           }) {
            return true
        }
        guard let gitDir = gitDirectory(forProject: projectRoot, scopeRoot: scopeRoot) else { return false }
        return gitLockFiles.contains { modificationDate(gitDir.appendingPathComponent($0)) != nil }
    }

    enum Activity: Equatable { case recent, none, tooBigToCheck }
    enum LastChange: Equatable { case changed(Date), tooBigToCheck, unknown }

    /// When anything in the project last changed: cheap signals first, then a bounded walk. It
    /// stops at the first change after `stopAfter` (enough for every period); otherwise it reads
    /// on and gives the newest change it found.
    static func lastChange(
        projectRoot: URL,
        artifactPaths: [URL],
        scopeRoot: URL,
        stopAfter: Date,
        entryLimit: Int = walkEntryLimit
    ) -> LastChange {
        var newest: Date?
        func note(_ date: Date?) -> Bool {
            guard let date else { return false }
            if date > (newest ?? .distantPast) { newest = date }
            return date > stopAfter
        }
        if artifactPaths.contains(where: { note(modificationDate($0)) }) { return .changed(newest!) }
        if let gitDir = gitDirectory(forProject: projectRoot, scopeRoot: scopeRoot),
           gitActivityFiles.contains(where: { note(modificationDate(gitDir.appendingPathComponent($0))) }) {
            return .changed(newest!)
        }
        if note(modificationDate(projectRoot)) { return .changed(newest!) }

        let keys: [URLResourceKey] = [.contentModificationDateKey, .isDirectoryKey, .isSymbolicLinkKey]
        guard let enumerator = FileManager.default.enumerator(
            at: projectRoot, includingPropertiesForKeys: keys, options: [], errorHandler: { _, _ in true }
        ) else { return newest.map(LastChange.changed) ?? .unknown }
        let offeredPaths = Set(artifactPaths.map { $0.resolvingSymlinksInPath().path })
        var entriesRead = 0
        for case let url as URL in enumerator {
            entriesRead += 1
            if entriesRead > entryLimit { return .tooBigToCheck }
            guard let values = try? url.resourceValues(forKeys: Set(keys)), values.isSymbolicLink != true else { continue }
            if note(values.contentModificationDate) { return .changed(newest!) }
            guard values.isDirectory == true else { continue }
            let name = url.lastPathComponent
            if isNeverEdited(folderName: name)
                || (ProjectArtifactCatalog.artifactFolderNames.contains(name)
                    && (offeredPaths.contains(url.resolvingSymlinksInPath().path) || isBuildOutput(url, named: name))) {
                enumerator.skipDescendants()
            }
        }
        return newest.map(LastChange.changed) ?? .unknown
    }

    /// Folders nobody edits by hand, skipped wherever they sit in the project.
    static let neverEditedFolderNames: Set<String> = [
        ".git", "node_modules", "venv", "Pods", "DerivedDataCache", "dist-newstyle", "zig-cache",
    ]

    static func isNeverEdited(folderName name: String) -> Bool {
        neverEditedFolderNames.contains(name)
            || (name.hasPrefix(".") && ProjectArtifactCatalog.artifactFolderNames.contains(name))
    }

    /// Whether a folder with an artifact's name sits in a project of the kind that produces it.
    static func isBuildOutput(_ url: URL, named name: String) -> Bool {
        ProjectArtifactCatalog.rules.contains { rule in
            let parts = rule.folder.split(separator: "/").map(String.init)
            guard parts.last == name else { return false }
            var root = url
            for part in parts.reversed() {
                guard root.lastPathComponent == part else { return false }
                root.deleteLastPathComponent()
            }
            return rule.matchesRoot(root)
        }
    }

    /// Whether anything in the project changed after `cutoff`: cheap signals first,
    /// then a bounded walk that stops at the first recent entry.
    static func activity(
        since cutoff: Date,
        projectRoot: URL,
        artifactPaths: [URL],
        scopeRoot: URL,
        entryLimit: Int = walkEntryLimit
    ) -> Activity {
        func isRecent(_ url: URL) -> Bool { (modificationDate(url) ?? .distantPast) > cutoff }

        if artifactPaths.contains(where: isRecent) { return .recent }
        if let gitDir = gitDirectory(forProject: projectRoot, scopeRoot: scopeRoot),
           gitActivityFiles.contains(where: { isRecent(gitDir.appendingPathComponent($0)) }) {
            return .recent
        }
        if isRecent(projectRoot) { return .recent }

        let keys: [URLResourceKey] = [.contentModificationDateKey, .isDirectoryKey, .isSymbolicLinkKey]
        guard let enumerator = FileManager.default.enumerator(
            at: projectRoot, includingPropertiesForKeys: keys, options: [], errorHandler: { _, _ in true }
        ) else { return .none }
        let offeredPaths = Set(artifactPaths.map { $0.resolvingSymlinksInPath().path })
        var entriesRead = 0
        for case let url as URL in enumerator {
            entriesRead += 1
            if entriesRead > entryLimit { return .tooBigToCheck }
            guard let values = try? url.resourceValues(forKeys: Set(keys)), values.isSymbolicLink != true else { continue }
            if let date = values.contentModificationDate, date > cutoff { return .recent }
            guard values.isDirectory == true else { continue }
            let name = url.lastPathComponent
            if isNeverEdited(folderName: name)
                || (ProjectArtifactCatalog.artifactFolderNames.contains(name)
                    && (offeredPaths.contains(url.resolvingSymlinksInPath().path) || isBuildOutput(url, named: name))) {
                enumerator.skipDescendants()
            }
        }
        return .none
    }

    /// The git dir of the repository holding the project, which may sit above it in a
    /// monorepo. Never looks above the chosen folder: the sandbox grants nothing there.
    static func gitDirectory(forProject projectRoot: URL, scopeRoot: URL) -> URL? {
        let scopePath = scopeRoot.standardizedFileURL.path
        var candidate = projectRoot.standardizedFileURL
        while candidate.path == scopePath || candidate.path.hasPrefix(scopePath + "/") {
            let dotGit = candidate.appendingPathComponent(".git", isDirectory: false)
            if modificationDate(dotGit) != nil {
                return gitDirectory(forRepository: candidate, scopePath: scopePath)
            }
            candidate.deleteLastPathComponent()
        }
        return nil
    }

    /// `<repo>/.git`, or in a linked worktree the `gitdir:` it names, when that stays inside the scope.
    private static func gitDirectory(forRepository repository: URL, scopePath: String) -> URL? {
        let dotGit = repository.appendingPathComponent(".git", isDirectory: false)
        guard let attributes = try? FileManager.default.attributesOfItem(atPath: dotGit.path),
              attributes[.type] as? FileAttributeType != .typeSymbolicLink else { return nil }
        if attributes[.type] as? FileAttributeType == .typeDirectory { return dotGit }
        guard let text = try? String(contentsOf: dotGit, encoding: .utf8),
              let line = text.split(whereSeparator: \.isNewline).first(where: {
                  $0.trimmingCharacters(in: .whitespaces).lowercased().hasPrefix("gitdir:")
              }) else { return nil }
        let path = line.trimmingCharacters(in: .whitespaces).dropFirst("gitdir:".count)
            .trimmingCharacters(in: .whitespaces)
        let gitDir = (path.hasPrefix("/") ? URL(fileURLWithPath: path) : repository.appendingPathComponent(path))
            .standardizedFileURL
        return gitDir.path.hasPrefix(scopePath + "/") ? gitDir : nil
    }

    /// `lstat` date: a link is not followed.
    static func modificationDate(_ url: URL) -> Date? {
        (try? FileManager.default.attributesOfItem(atPath: url.path))?[.modificationDate] as? Date
    }
}

/// Working directories of the user's own processes. Listed with sysctl because
/// `proc_listallpids` is denied inside the App Sandbox.
enum ProcessWorkingDirectories {
    static func allProcessIDs() -> [pid_t]? {
        var mib: [Int32] = [CTL_KERN, KERN_PROC, KERN_PROC_ALL, 0]
        var size = 0
        guard sysctl(&mib, UInt32(mib.count), nil, &size, nil, 0) == 0, size > 0 else { return nil }
        // Headroom for processes started between the two calls.
        size += size / 8
        var processes = [kinfo_proc](repeating: kinfo_proc(), count: size / MemoryLayout<kinfo_proc>.stride)
        guard sysctl(&mib, UInt32(mib.count), &processes, &size, nil, 0) == 0 else { return nil }
        return processes.prefix(size / MemoryLayout<kinfo_proc>.stride).map(\.kp_proc.p_pid).filter { $0 > 0 }
    }

    static func currentWorkingDirectory(of pid: pid_t) -> String? {
        var info = proc_vnodepathinfo()
        let size = MemoryLayout<proc_vnodepathinfo>.stride
        guard proc_pidinfo(pid, PROC_PIDVNODEPATHINFO, 0, &info, Int32(size)) == Int32(size) else { return nil }
        return withUnsafePointer(to: &info.pvi_cdir.vip_path) { pointer in
            pointer.withMemoryRebound(to: CChar.self, capacity: Int(MAXPATHLEN)) { String(cString: $0) }
        }
    }

    /// Nil when the process list itself could not be read, so "nothing in use" is never
    /// confused with "could not look".
    static func allDirectoriesIfReadable() -> Set<String>? {
        guard let pids = allProcessIDs() else { return nil }
        var directories: Set<String> = []
        var readAny = false
        for pid in pids {
            guard let cwd = currentWorkingDirectory(of: pid) else { continue }
            readAny = true
            guard !cwd.isEmpty, cwd != "/" else { continue }
            directories.insert((cwd as NSString).standardizingPath)
        }
        // Every read refused (as a sandbox may): that is "could not look", not "none in use".
        return readAny ? directories : nil
    }
}

// MARK: - Scanner (Purge's DevScanner project discovery, inside one chosen folder)

enum DevProjectScanner {
    struct Options: Sendable {
        /// Days without activity before a project is offered; 0 shows everything, with
        /// recently used projects held at Check First (Purge's "Show all").
        var staleDays = 180
        var maxDepth = 4
        var activityEntryLimit = ProjectActivityPolicy.walkEntryLimit
        var sizeEntryLimit = 500_000
        /// The shortest period on the menu: a change newer than this is all the scan must find.
        var shortestPeriodDays = 30
    }

    /// A listing this large is not walked into (Purge's limit).
    static let maxDirectoryEntriesBeforeSkip = 2_000

    static func scan(
        root: URL,
        options: Options = Options(),
        now: Date = Date(),
        live: ProjectActivityPolicy.LiveContext = .current(),
        isCancelled: () -> Bool = { false }
    ) -> DevProjectScanResult {
        var result = DevProjectScanResult(root: root)
        result.processCheckAvailable = live.workingDirectories != nil
        let (roots, partialWalk) = findProjectRoots(in: root, maxDepth: options.maxDepth, isCancelled: isCancelled)
        result.partial = partialWalk
        for (projectRoot, types) in roots {
            if isCancelled() {
                result.cancelled = true
                result.partial = true
                break
            }
            switch sizeProjectGroup(projectRoot: projectRoot, types: types, scopeRoot: root,
                                    options: options, now: now, live: live) {
            case .group(let group): result.groups.append(group)
            case .inUse:
                result.skippedInUse += 1
                result.inUseProjects.append(projectRoot.lastPathComponent)
            case .recent: result.skippedRecent += 1
            case .nothing: break
            }
        }
        result.groups.sort { $0.totalBytes > $1.totalBytes }
        if !result.cancelled {
            let leftovers = DevLeftoverScanner.scan(scopeRoot: root, projectRoots: roots.map(\.0),
                                                    sizeEntryLimit: options.sizeEntryLimit, isCancelled: isCancelled)
            result.leftovers = leftovers.items
            result.leftoversInUse = leftovers.skippedInUse
        }
        return result
    }

    /// Project roots under `root`, shallowest first, and whether part of the tree was not walked.
    static func findProjectRoots(
        in root: URL,
        maxDepth: Int,
        isCancelled: () -> Bool = { false }
    ) -> (roots: [(URL, [ProjectType])], partial: Bool) {
        let fm = FileManager.default
        var found: [(URL, [ProjectType])] = []
        var partial = false

        func shouldSkipDescending(into name: String) -> Bool {
            ProjectArtifactCatalog.artifactFolderNames.contains(name)
                || ["DerivedData", "android", "ios"].contains(name)
        }

        func walk(_ directory: URL, depth: Int) {
            guard depth <= maxDepth else { return }
            guard !isCancelled() else {
                partial = true
                return
            }
            let listing = try? fm.contentsOfDirectory(
                at: directory,
                includingPropertiesForKeys: [.isDirectoryKey, .isSymbolicLinkKey, .isHiddenKey],
                options: [.skipsPackageDescendants]
            )
            let types = projectTypes(at: directory, listing: listing)
            if !types.isEmpty { found.append((directory, types)) }
            guard depth < maxDepth, let entries = listing else { return }
            guard entries.count <= maxDirectoryEntriesBeforeSkip else {
                partial = true
                return
            }
            for entry in entries {
                let name = entry.lastPathComponent
                if name.hasPrefix(".") || shouldSkipDescending(into: name) { continue }
                let values = try? entry.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey])
                guard values?.isSymbolicLink != true, values?.isDirectory == true else { continue }
                walk(entry, depth: depth + 1)
            }
        }

        walk(root, depth: 0)
        return (found, partial)
    }

    /// The project types a folder's markers name.
    static func projectTypes(at directory: URL, listing: [URL]?) -> [ProjectType] {
        let fm = FileManager.default
        let names = listing.map { Set($0.map { $0.lastPathComponent.lowercased() }) }

        func exists(_ relative: String) -> Bool {
            if let names, !names.contains(relative.prefix { $0 != "/" }.lowercased()) { return false }
            return fm.fileExists(atPath: directory.appendingPathComponent(relative).path)
        }
        func anyExists(_ relatives: [String]) -> Bool { relatives.contains(where: exists) }

        var result: Set<ProjectType> = []
        let simpleMarkers: [(ProjectType, [String])] = [
            (.node, ["package.json"]), (.rust, ["Cargo.toml"]), (.flutter, ["pubspec.yaml"]),
            (.python, ["requirements.txt", "pyproject.toml", "tox.ini"]), (.elixir, ["mix.exs"]),
            (.swiftPackage, ["Package.swift"]), (.maven, ["pom.xml"]), (.sbt, ["build.sbt"]),
            (.composer, ["composer.json"]), (.bundler, ["Gemfile"]), (.haskellStack, ["stack.yaml"]),
            (.zig, ["build.zig"]), (.ocamlDune, ["dune-project"]), (.cmake, ["CMakeLists.txt"]),
            (.godot, ["project.godot"]), (.unity, ["ProjectSettings/ProjectVersion.txt"]),
        ]
        for (type, markers) in simpleMarkers where anyExists(markers) { result.insert(type) }

        if anyExists(["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts",
                      "android/build.gradle", "android/build.gradle.kts"]) {
            result.insert(.androidGradle)
            let isAndroid = anyExists(["android/build.gradle", "android/build.gradle.kts",
                                       "app/src/main/AndroidManifest.xml"])
            if !isAndroid, anyExists(["build.gradle", "build.gradle.kts"]) { result.insert(.gradleJVM) }
        }

        for child in listing ?? [] where (try? child.resourceValues(forKeys: [.isHiddenKey]).isHidden) != true {
            let name = child.lastPathComponent
            if name.hasSuffix(".xcodeproj") || name.hasSuffix(".xcworkspace") { result.insert(.xcode) }
            switch child.pathExtension.lowercased() {
            case "csproj", "fsproj", "vbproj", "sln": result.insert(.dotnet)
            case "cabal": result.insert(.haskellCabal)
            case "tf": result.insert(.terraform)
            case "uproject": result.insert(.unreal)
            default: continue
            }
        }
        return result.sorted { $0.rawValue < $1.rawValue }
    }

    enum GroupOutcome {
        case group(ProjectGroup)
        case inUse
        case recent
        case nothing
    }

    static func sizeProjectGroup(
        projectRoot: URL,
        types: [ProjectType],
        scopeRoot: URL,
        options: Options,
        now: Date,
        live: ProjectActivityPolicy.LiveContext
    ) -> GroupOutcome {
        let rows = collectArtifacts(projectRoot: projectRoot, types: types)
        guard !rows.isEmpty else { return .nothing }
        // A project someone is using keeps all of its folders.
        if ProjectActivityPolicy.isInUse(projectRoot: projectRoot, live: live, scopeRoot: scopeRoot) { return .inUse }

        // Every project is kept with when it last changed; the period is applied on screen, so
        // changing it never scans again. Looking stops at a change newer than the shortest period.
        let earliestCutoff = Calendar.current.date(byAdding: .day, value: -options.shortestPeriodDays, to: now) ?? now
        let checkFirstReason: ProjectCheckFirstReason?
        let lastActivity: Date?
        switch ProjectActivityPolicy.lastChange(
            projectRoot: projectRoot, artifactPaths: rows.map(\.path), scopeRoot: scopeRoot,
            stopAfter: earliestCutoff, entryLimit: options.activityEntryLimit
        ) {
        case .changed(let date):
            lastActivity = date
            checkFirstReason = nil
        case .tooBigToCheck:
            lastActivity = nil
            checkFirstReason = .tooBigToCheck
        case .unknown:
            lastActivity = nil
            checkFirstReason = nil
        }

        let artifacts = rows.map { row -> ProjectCacheArtifact in
            let size = directorySize(row.path, entryLimit: options.sizeEntryLimit)
            // A folder not fully measured is never shown as Safe to Clean.
            let reason = checkFirstReason ?? (size.complete ? nil : .sizeNotMeasured)
            return ProjectCacheArtifact(
                kind: row.rule.kind,
                folder: row.rule.folder,
                path: row.path,
                projectRoot: projectRoot,
                sizeBytes: size.bytes,
                sizeIsLowerBound: !size.complete,
                lastModified: ProjectActivityPolicy.modificationDate(row.path),
                safety: reason == nil ? row.rule.level : .checkFirst,
                checkFirstReason: reason,
                reinstallCommand: row.rule.reinstallCommand(root: projectRoot)
            )
        }.sorted { $0.sizeBytes > $1.sizeBytes }

        return .group(ProjectGroup(
            displayName: projectRoot.lastPathComponent,
            rootPath: projectRoot,
            inferredTypes: types,
            artifacts: artifacts,
            lastActivity: lastActivity
        ))
    }

    /// Existing, real (never linked) artifact folders whose rule anchors on this root.
    static func collectArtifacts(projectRoot root: URL, types: [ProjectType]) -> [(rule: ProjectArtifactRule, path: URL)] {
        let detected = Set(types)
        var unique: [String: (rule: ProjectArtifactRule, path: URL)] = [:]
        for rule in ProjectArtifactCatalog.rules where detected.contains(rule.projectType) {
            // Re-checked per rule: a Python project with requirements.txt but no tox.ini
            // must not offer `.tox`.
            guard rule.matchesRoot(root) else { continue }
            let artifact = root.appendingPathComponent(rule.folder, isDirectory: true)
            guard isRealDirectory(artifact, under: root), !rule.refusesArtifact(at: artifact) else { continue }
            unique[artifact.path] = (rule, artifact)
        }
        return Array(unique.values)
    }

    /// A directory reached without crossing a link, so it really lies inside the project.
    private static func isRealDirectory(_ url: URL, under root: URL) -> Bool {
        var current = root
        for component in url.path.dropFirst(root.path.count).split(separator: "/") {
            current.appendPathComponent(String(component))
            guard let attributes = try? FileManager.default.attributesOfItem(atPath: current.path),
                  attributes[.type] as? FileAttributeType == .typeDirectory else { return false }
        }
        return true
    }

    /// Allocated bytes of the regular files inside `url`; links are not followed.
    static func directorySize(_ url: URL, entryLimit: Int) -> (bytes: Int64, complete: Bool) {
        let keys: [URLResourceKey] = [.isRegularFileKey, .totalFileAllocatedSizeKey]
        guard let enumerator = FileManager.default.enumerator(
            at: url, includingPropertiesForKeys: keys, options: [], errorHandler: { _, _ in true }
        ) else { return (0, false) }
        var total: Int64 = 0
        var entries = 0
        for case let file as URL in enumerator {
            entries += 1
            if entries > entryLimit { return (total, false) }
            guard let values = try? file.resourceValues(forKeys: Set(keys)), values.isRegularFile == true else { continue }
            total += Int64(values.totalFileAllocatedSize ?? 0)
        }
        return (total, true)
    }
}
