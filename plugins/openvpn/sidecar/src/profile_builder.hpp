#pragma once

#include "control_channel.hpp"
#include "json.hpp"

#include <map>
#include <optional>
#include <string>
#include <vector>

namespace protunel {

struct BuiltProfile
{
    std::string content; // Complete in-memory OpenVPN profile (never written to disk).
    std::string username;
    std::string password;
    std::string key_passphrase;
    std::string http_proxy_user;
    std::string http_proxy_password;
    std::string compression_mode = "asym";
    bool enable_legacy_algorithms = false;
    bool enable_non_preferred_dc_algorithms = false;
    bool used_session_token = false;
    std::vector<std::string> config_routes; // Optional extra CIDR routes from config.

    void zeroize() noexcept;
};

struct ProfileBuildResult
{
    bool ok = false;
    std::string error_message;
    BuiltProfile profile;
};

// Reconstructs an OpenVPN 3 profile strictly in memory from start.config.publicProfile
// and start.secrets, rejecting forbidden directives as defense-in-depth.
ProfileBuildResult build_profile_in_memory(const StartMessage &start);

} // namespace protunel
