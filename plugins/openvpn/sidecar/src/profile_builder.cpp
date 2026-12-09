#include "profile_builder.hpp"
#include "platform.hpp"

#include <algorithm>
#include <cctype>
#include <set>
#include <sstream>

namespace protunel {

void BuiltProfile::zeroize() noexcept
{
    secure_zero_string(content);
    secure_zero_string(username);
    secure_zero_string(password);
    secure_zero_string(key_passphrase);
    secure_zero_string(http_proxy_user);
    secure_zero_string(http_proxy_password);
}

namespace {

std::string to_lower_ascii(std::string_view sv)
{
    std::string out;
    out.reserve(sv.size());
    for (unsigned char c : sv)
        out.push_back(static_cast<char>(std::tolower(c)));
    return out;
}

std::string trim_ascii(std::string_view sv)
{
    size_t b = 0;
    while (b < sv.size() && (sv[b] == ' ' || sv[b] == '\t' || sv[b] == '\r' || sv[b] == '\n'))
        ++b;
    size_t e = sv.size();
    while (e > b && (sv[e - 1] == ' ' || sv[e - 1] == '\t' || sv[e - 1] == '\r' || sv[e - 1] == '\n'))
        --e;
    return std::string(sv.substr(b, e - b));
}

bool has_inline_block(const std::string &profile, const std::string &tag)
{
    std::string open_tag = "<" + tag + ">";
    return profile.find(open_tag) != std::string::npos;
}

void append_inline_block(std::string &profile, const std::string &tag, const std::string &body)
{
    if (body.empty())
        return;
    if (!profile.empty() && profile.back() != '\n')
        profile.push_back('\n');
    profile += "<" + tag + ">\n";
    profile += body;
    if (body.back() != '\n')
        profile.push_back('\n');
    profile += "</" + tag + ">\n";
}

// Defense-in-depth: reject dangerous directives even if a caller bypassed --parse.
bool check_forbidden_directives(const std::string &public_profile, std::string &err_out)
{
    static const std::set<std::string> kForbidden = {
        "up",
        "down",
        "route-up",
        "route-pre-down",
        "tls-verify",
        "ipchange",
        "client-connect",
        "client-disconnect",
        "learn-address",
        "auth-user-pass-verify",
        "plugin",
        "script-security",
        "config",
    };

    std::istringstream iss(public_profile);
    std::string line;
    std::string active_block;
    size_t line_no = 0;

    while (std::getline(iss, line))
    {
        ++line_no;
        std::string t = trim_ascii(line);
        if (t.empty())
            continue;

        if (!active_block.empty())
        {
            if (t == "</" + active_block + ">")
                active_block.clear();
            continue;
        }

        if (t[0] == '#' || t[0] == ';')
            continue;

        if (t.size() >= 3 && t.front() == '<' && t.back() == '>' && t[1] != '/')
        {
            active_block = t.substr(1, t.size() - 2);
            continue;
        }

        // Extract first two whitespace-delimited tokens.
        std::istringstream lss(t);
        std::string directive;
        std::string arg1;
        lss >> directive;
        lss >> arg1;

        std::string dir_lower = to_lower_ascii(directive);
        if (kForbidden.count(dir_lower) > 0)
        {
            err_out = "forbidden directive '" + directive + "' at line " + std::to_string(line_no);
            return false;
        }
        if ((dir_lower == "dev" || dir_lower == "dev-type") &&
            to_lower_ascii(arg1).rfind("tap", 0) == 0)
        {
            err_out = "L2 tap mode ('" + directive + " " + arg1 + "') is not supported";
            return false;
        }
    }

    if (!active_block.empty())
    {
        err_out = "unclosed inline block <" + active_block + "> in publicProfile";
        return false;
    }

    return true;
}

// Parse a 1- or 2-line inline <auth-user-pass> or <http-proxy-user> block into user + pass.
void parse_two_line_creds(const std::string &block, std::string &user, std::string &pass)
{
    std::istringstream iss(block);
    std::string line1, line2;
    if (std::getline(iss, line1))
    {
        line1 = trim_ascii(line1);
        if (!line1.empty() && user.empty())
            user = line1;
    }
    if (std::getline(iss, line2))
    {
        if (!line2.empty() && line2.back() == '\r')
            line2.pop_back();
        if (!line2.empty() && pass.empty())
            pass = line2;
    }
    secure_zero_string(line1);
    secure_zero_string(line2);
}

// Map secret key names (both kebab-case from ovpn-profile and camelCase from protocol spec)
// to their OpenVPN inline block tag name, or empty string if not an inline block.
std::string secret_key_to_inline_tag(const std::string &key)
{
    static const std::map<std::string, std::string> kMap = {
        {"ca", "ca"},
        {"cert", "cert"},
        {"extra-certs", "extra-certs"},
        {"extraCerts", "extra-certs"},
        {"key", "key"},
        {"tls-auth", "tls-auth"},
        {"tlsAuth", "tls-auth"},
        {"tls-crypt", "tls-crypt"},
        {"tlsCrypt", "tls-crypt"},
        {"tls-crypt-v2", "tls-crypt-v2"},
        {"tlsCryptV2", "tls-crypt-v2"},
        {"pkcs12", "pkcs12"},
        {"secret", "secret"},
        {"crl-verify", "crl-verify"},
        {"crlVerify", "crl-verify"},
        {"dh", "dh"},
    };
    auto it = kMap.find(key);
    return it == kMap.end() ? std::string() : it->second;
}

} // namespace

ProfileBuildResult build_profile_in_memory(const StartMessage &start)
{
    ProfileBuildResult res;

    auto pub_it = start.config.find("publicProfile");
    if (pub_it == start.config.end() || !pub_it->second.is_string() ||
        pub_it->second.as_string().empty())
    {
        res.error_message = "start.config.publicProfile is missing or empty";
        return res;
    }

    const std::string &public_profile = pub_it->second.as_string();
    if (!check_forbidden_directives(public_profile, res.error_message))
        return res;

    res.profile.content = public_profile;

    // Non-secret config options.
    if (auto it = start.config.find("username"); it != start.config.end() && it->second.is_string())
        res.profile.username = it->second.as_string();

    if (auto it = start.config.find("httpProxyUser");
        it != start.config.end() && it->second.is_string())
        res.profile.http_proxy_user = it->second.as_string();

    if (auto it = start.config.find("compressionMode");
        it != start.config.end() && it->second.is_string() && !it->second.as_string().empty())
        res.profile.compression_mode = it->second.as_string();

    if (auto it = start.config.find("enableLegacyAlgorithms");
        it != start.config.end() && it->second.is_bool())
        res.profile.enable_legacy_algorithms = it->second.as_bool();

    if (auto it = start.config.find("enableNonPreferredDCAlgorithms");
        it != start.config.end() && it->second.is_bool())
        res.profile.enable_non_preferred_dc_algorithms = it->second.as_bool();

    if (auto it = start.config.find("routes"); it != start.config.end() && it->second.is_array())
    {
        for (const auto &el : it->second.as_array())
        {
            if (el.is_string() && !el.as_string().empty())
                res.profile.config_routes.push_back(el.as_string());
        }
    }

    // Re-insert secret inline blocks and extract credential secrets.
    for (const auto &[key, val] : start.secrets)
    {
        if (val.empty())
            continue;

        std::string tag = secret_key_to_inline_tag(key);
        if (!tag.empty())
        {
            // Avoid duplicating a block already present in publicProfile (e.g. <ca>, <cert>).
            if (!has_inline_block(res.profile.content, tag))
                append_inline_block(res.profile.content, tag, val);
            continue;
        }

        if (key == "password")
        {
            res.profile.password = val;
        }
        else if (key == "keyPassphrase" || key == "key-passphrase" || key == "privateKeyPassword")
        {
            res.profile.key_passphrase = val;
        }
        else if (key == "httpProxyPassword" || key == "http-proxy-password")
        {
            res.profile.http_proxy_password = val;
        }
        else if (key == "auth-user-pass")
        {
            parse_two_line_creds(val, res.profile.username, res.profile.password);
        }
        else if (key == "http-proxy-user")
        {
            parse_two_line_creds(val, res.profile.http_proxy_user, res.profile.http_proxy_password);
        }
    }

    // Apply RAM-only session resumption token if supplied by protunel.
    if (start.session_token && !start.session_token->empty())
    {
        secure_zero_string(res.profile.password);
        res.profile.password = *start.session_token;
        res.profile.used_session_token = true;
    }

    res.ok = true;
    return res;
}

} // namespace protunel
