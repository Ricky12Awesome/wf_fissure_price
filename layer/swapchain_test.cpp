// Exercise the actual swapchain hook without a window, driver, or game process.
#include "layer.cpp"
#include <iostream>

static VkImageUsageFlags surface_usage =
    VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
static VkResult caps_result = VK_SUCCESS, images_result = VK_SUCCESS, semaphore_result = VK_SUCCESS;
static VkResult pipeline_result = VK_ERROR_OUT_OF_DEVICE_MEMORY;
static unsigned pipelines = 0;
static VkSwapchainCreateInfoKHR forwarded{};
static void expect(bool condition, const char *message) {
    if (!condition)
        throw std::runtime_error(message);
}

int main() try {
    char temp[] = "/tmp/wffp-swapchain-XXXXXX";
    expect(mkdtemp(temp), "temporary session");
    setenv("WFFP_SESSION", temp, 1);
    auto log_path = std::string(temp) + "/layer.log";
    setenv("WFFP_LOG_FILE", log_path.c_str(), 1);
    setenv("WFFP_GAME_COLOR_SPACE", "auto", 1);
    auto d = std::make_shared<wffp::Device>();
    d->instance = std::make_shared<wffp::Instance>();
    d->instance->caps = [](VkPhysicalDevice, VkSurfaceKHR, VkSurfaceCapabilitiesKHR *caps) {
        caps->supportedUsageFlags = surface_usage;
        return caps_result;
    };
    d->CreateSwapchainKHR = [](VkDevice, const VkSwapchainCreateInfoKHR *info,
                              const VkAllocationCallbacks *, VkSwapchainKHR *out) {
        forwarded = *info;
        *out = VK_NULL_HANDLE;
        return VK_SUCCESS;
    };
    d->DestroySwapchainKHR = [](VkDevice, VkSwapchainKHR, const VkAllocationCallbacks *) {};
    d->GetSwapchainImagesKHR = [](VkDevice, VkSwapchainKHR, uint32_t *n, VkImage *images) {
        *n = 2;
        if (images)
            images[0] = images[1] = VK_NULL_HANDLE;
        return images_result;
    };
    d->CreateSemaphore = [](VkDevice, const VkSemaphoreCreateInfo *, const VkAllocationCallbacks *,
                            VkSemaphore *out) {
        *out = VK_NULL_HANDLE;
        return semaphore_result;
    };
    d->CreateDescriptorSetLayout = [](VkDevice, const VkDescriptorSetLayoutCreateInfo *,
                                      const VkAllocationCallbacks *, VkDescriptorSetLayout *) {
        return VK_SUCCESS;
    };
    d->CreatePipelineLayout = [](VkDevice, const VkPipelineLayoutCreateInfo *,
                                 const VkAllocationCallbacks *, VkPipelineLayout *) {
        return VK_SUCCESS;
    };
    d->CreateShaderModule = [](VkDevice, const VkShaderModuleCreateInfo *,
                               const VkAllocationCallbacks *, VkShaderModule *) {
        return VK_SUCCESS;
    };
    d->DestroyShaderModule = [](VkDevice, VkShaderModule, const VkAllocationCallbacks *) {};
    d->CreateComputePipelines = [](VkDevice, VkPipelineCache, uint32_t,
                                   const VkComputePipelineCreateInfo *,
                                   const VkAllocationCallbacks *, VkPipeline *out) {
        ++pipelines;
        if (pipeline_result == VK_SUCCESS)
            *out = (VkPipeline)(uintptr_t(1));
        return pipeline_result;
    };
    wffp::devices[VK_NULL_HANDLE] = d;
    VkSwapchainCreateInfoKHR info{VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR};
    info.imageFormat = VK_FORMAT_A2B10G10R10_UNORM_PACK32;
    info.imageColorSpace = VK_COLOR_SPACE_HDR10_ST2084_EXT;
    info.imageExtent = {2560, 1440};
    info.imageArrayLayers = 1;
    info.imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    info.presentMode = VK_PRESENT_MODE_FIFO_KHR;
    VkColorSpaceKHR decoded_space{};
    auto create = [&] {
        VkSwapchainKHR swap;
        expect(wffpCreateSwapchainKHR(VK_NULL_HANDLE, &info, nullptr, &swap) == VK_SUCCESS,
               "HUD failure must not fail the game's swapchain creation");
        bool enabled = wffp::swaps.at(swap)->enabled;
        decoded_space = wffp::swaps.at(swap)->space;
        wffpDestroySwapchainKHR(VK_NULL_HANDLE, swap, nullptr);
        return enabled;
    };
    expect(create() && pipelines == 1, "a failed shader must not prevent attaching");
    pipeline_result = VK_SUCCESS;
    expect(create(), "HDR10/PQ swapchain should attach");
    expect(pipelines == 2 && d->pipeline, "the HUD shader should be compiled before it is needed");
    expect(forwarded.imageColorSpace == info.imageColorSpace, "HDR color space must be preserved");
    expect((forwarded.imageUsage & surface_usage) == surface_usage, "transfer usage should be added");
    info.imageFormat = VK_FORMAT_R16G16B16A16_SFLOAT;
    info.imageColorSpace = VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT;
    expect(create(), "scRGB swapchain should attach");
    expect(pipelines == 2, "swapchains should share the HUD shader");
    info.imageColorSpace = VK_COLOR_SPACE_PASS_THROUGH_EXT;
    expect(!create(), "unknown color space must not be misinterpreted as SDR");
    info.imageExtent = {1920, 1080};
    expect(!create() && d->swapchain_rejections.size() == 1, "resize should not repeat diagnostics");
    expect(forwarded.imageUsage == info.imageUsage, "unsupported swapchain must remain untouched");

    // Exact reported Wine/Wayland HDR configuration. Existing transfer usage
    // permits capture without querying or changing the surface's presentation.
    wffp::wayland_surfaces[info.surface] = true;
    setenv("WINEPREFIX", temp, 1);
    info.imageFormat = VK_FORMAT_A2B10G10R10_UNORM_PACK32;
    info.imageExtent = {2560, 1440};
    info.flags = 0x2c0;
    info.imageUsage = 0x13;
    auto query_caps = d->instance->caps;
    d->instance->caps = nullptr;
    expect(create(), "Wine/Wayland 10-bit pass-through should attach automatically");
    expect(decoded_space == VK_COLOR_SPACE_HDR10_ST2084_EXT, "10-bit pixels should use PQ decoding");
    expect(forwarded.imageColorSpace == VK_COLOR_SPACE_PASS_THROUGH_EXT && forwarded.flags == 0x2c0 &&
               forwarded.imageUsage == 0x13, "native presentation settings must be preserved");
    expect(wffp::fs::exists(wffp::pidfile("wayland")), "Wayland portal shortcuts should be discoverable");
    info.imageFormat = VK_FORMAT_A2R10G10B10_UNORM_PACK32;
    expect(create() && decoded_space == VK_COLOR_SPACE_HDR10_ST2084_EXT, "BGRA 10-bit pass-through HDR");
    info.imageFormat = VK_FORMAT_R16G16B16A16_SFLOAT;
    expect(create() && decoded_space == VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT, "float16 pass-through scRGB");
    info.imageFormat = VK_FORMAT_B8G8R8A8_UNORM;
    expect(create() && decoded_space == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR, "8-bit pass-through SDR");
    info.imageFormat = VK_FORMAT_A2B10G10R10_UNORM_PACK32;
    setenv("WFFP_GAME_COLOR_SPACE", "srgb", 1);
    expect(create() && decoded_space == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR, "10-bit SDR override");
    info.imageColorSpace = VK_COLOR_SPACE_HDR10_ST2084_EXT;
    expect(create() && decoded_space == VK_COLOR_SPACE_HDR10_ST2084_EXT, "labelled HDR must ignore overrides");
    info.imageColorSpace = VK_COLOR_SPACE_PASS_THROUGH_EXT;
    info.imageFormat = VK_FORMAT_R16G16B16A16_SFLOAT;
    setenv("WFFP_GAME_COLOR_SPACE", "hdr10", 1);
    expect(!create(), "incompatible encoding override must not treat float16 as packed HDR10");
    setenv("WFFP_GAME_COLOR_SPACE", "auto", 1);
    wffp::wayland_surfaces.clear();
    d->instance->caps = query_caps;
    info.flags = 0;
    info.imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    info.imageColorSpace = VK_COLOR_SPACE_EXTENDED_SRGB_LINEAR_EXT;
    surface_usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT;
    expect(!create(), "missing transfer usage must be reported");
    surface_usage |= VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
    caps_result = VK_ERROR_SURFACE_LOST_KHR;
    expect(!create(), "capability query failure must be reported");
    caps_result = VK_SUCCESS;
    wffp::fs::remove(wffp::pidfile("layer"));
    images_result = VK_ERROR_OUT_OF_HOST_MEMORY;
    expect(!create() && !wffp::fs::exists(wffp::pidfile("layer")),
           "failed image enumeration must not advertise attachment");
    images_result = VK_SUCCESS;
    semaphore_result = VK_ERROR_OUT_OF_DEVICE_MEMORY;
    expect(!create() && !wffp::fs::exists(wffp::pidfile("layer")),
           "failed semaphore allocation must not advertise attachment");
    std::ifstream input(log_path);
    std::string logs((std::istreambuf_iterator<char>(input)), {});
    for (const char *message : {"unknown pass-through encoding", "colorSpace=1000104013",
                                "surface lacks transfer", "surface capability query failed",
                                "swapchain image enumeration failed", "present semaphore allocation failed"})
        expect(logs.find(message) != std::string::npos, message);
    wffp::fs::remove_all(temp);
    std::cout << "HDR swapchain attachment and rejection diagnostics passed.\n";
} catch (const std::exception &error) {
    std::cerr << error.what() << '\n';
    return 1;
}
