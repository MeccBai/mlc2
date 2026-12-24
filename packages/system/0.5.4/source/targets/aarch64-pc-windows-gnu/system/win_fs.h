// Win64 ABI. Find buffers are opaque WIN32_FIND_DATAA storage.
int32_t DeleteFileA(const int8_t *path);
int32_t CreateDirectoryA(const int8_t *path, uint64_t attributes);
int32_t RemoveDirectoryA(const int8_t *path);
uint32_t GetFileAttributesA(const int8_t *path);
uint32_t GetLastError(void);
uint64_t FindFirstFileA(const int8_t *pattern, void *data);
int32_t FindNextFileA(uint64_t handle, void *data);
int32_t FindClose(uint64_t handle);
