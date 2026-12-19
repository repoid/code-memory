class RegistryError(Exception):
    """Base class for structured registry errors.

    Messages never contain secrets, raw database exceptions, or data owned by
    another project (data-model.md §2 project-context boundary).
    """


class ProjectNotFoundError(RegistryError):
    def __init__(self, project_id: object) -> None:
        super().__init__(f"unknown project: {project_id}")
        self.project_id = project_id


class RepositoryNotFoundError(RegistryError):
    def __init__(self, repository_id: object) -> None:
        super().__init__(f"unknown repository: {repository_id}")
        self.repository_id = repository_id


class BranchNotFoundError(RegistryError):
    def __init__(self, branch_id: object) -> None:
        super().__init__(f"unknown branch: {branch_id}")
        self.branch_id = branch_id


class InvalidCanonicalKeyError(RegistryError):
    """The submitted remote URL cannot produce a valid canonical_key (ADR-004)."""


class InvalidLocalPathError(RegistryError):
    """local_path is missing, relative, or outside the configured workspace root."""


class InvalidRegistryInputError(RegistryError):
    """A registry input violates a field-level limit or format."""


class LocalOnlyRegistrationError(RegistryError):
    """Remote-less registration is a separate, unapproved scheme (OQ-9 pending)."""


class RepositoryIdentityConflict(RegistryError):
    """The submitted canonical identity is already registered under another project.

    Identifies only the caller-submitted canonical identity; never the existing
    repository's project_id, owning project, record, or metadata.
    """

    code = "repository_identity_conflict"

    def __init__(self, canonical_key: str) -> None:
        super().__init__(f"canonical identity already registered: {canonical_key}")
        self.canonical_key = canonical_key


class ProjectSlugConflictError(RegistryError):
    def __init__(self, slug: str) -> None:
        super().__init__(f"project slug already registered: {slug}")
        self.slug = slug


class BranchAlreadyExistsError(RegistryError):
    def __init__(self, branch_name: str) -> None:
        super().__init__(f"branch already exists: {branch_name}")
        self.branch_name = branch_name


class BranchDefaultConflictError(RegistryError):
    def __init__(self) -> None:
        super().__init__("repository already has a default branch")
