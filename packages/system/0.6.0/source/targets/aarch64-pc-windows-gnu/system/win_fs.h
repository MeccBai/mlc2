// Win64 ABI. Find buffers are opaque WIN32_FIND_DATAA storage.
int32_t DeleteFileA(const int8_t *path);
int32_t CreateDirectoryA(const int8_t *path, uint64_t attributes);
int32_t RemoveDirectoryA(const int8_t *path);
uint32_t GetFileAttributesA(const int8_t *path);
uint32_t GetLastError(void);
uint64_t FindFirstFileA(const int8_t *pattern, void *data);
int32_t FindNextFileA(uint64_t handle, void *data);
int32_t FindClose(uint64_t handle);

// One outstanding OVERLAPPED request per dedicated file handle.
uint64_t CreateFileA(const int8_t *path, uint32_t access, uint32_t share, uint64_t security, uint32_t disposition, uint32_t flags, uint64_t template_file);
int32_t GetFileSizeEx(uint64_t file, int64_t *size);
int32_t ReadFile(uint64_t file, void *buffer, uint32_t count, uint64_t bytes_read, uint64_t *overlapped);
int32_t GetOverlappedResult(uint64_t file, uint64_t *overlapped, uint32_t *transferred, int32_t wait);
