cmake_minimum_required(VERSION 3.16)
project(orma_relay NONE)

# orma-relay comes from the cargo workspace one level up.

find_package(ament_cmake REQUIRED)

set(cargo_home $ENV{CARGO_HOME})
if(NOT cargo_home)
  set(cargo_home $ENV{HOME}/.cargo)
endif()
find_program(CARGO cargo PATHS ${cargo_home}/bin NO_DEFAULT_PATH)
if(NOT CARGO)
  message(FATAL_ERROR "rustup's cargo not found under ${cargo_home}/bin: install rustup")
endif()

set(WORKSPACE ${CMAKE_CURRENT_SOURCE_DIR}/../..)
set(CARGO_DIR ${CMAKE_CURRENT_BINARY_DIR}/cargo)
set(CARGO_ENV CARGO_TARGET_DIR=${CARGO_DIR} PATH=${cargo_home}/bin:$ENV{PATH})

# Always runs; cargo decides what is out of date. MAKEFLAGS and MFLAGS name make's jobserver
# pipes, which a custom target's command does not inherit.
add_custom_target(orma_relay_bin ALL
  COMMAND ${CMAKE_COMMAND} -E env --unset=MAKEFLAGS --unset=MFLAGS ${CARGO_ENV}
    ${CARGO} build --release --locked -p orma-relay
  WORKING_DIRECTORY ${WORKSPACE}
  USES_TERMINAL
  COMMENT "cargo build orma-relay")
install(PROGRAMS ${CARGO_DIR}/release/orma-relay DESTINATION bin)

# The systemd user unit. Enable with
# systemctl --user link <prefix>/share/orma_relay/systemd/orma-relay.service
configure_file(systemd/orma-relay.service.in ${CMAKE_CURRENT_BINARY_DIR}/orma-relay.service @ONLY)
install(FILES ${CMAKE_CURRENT_BINARY_DIR}/orma-relay.service
  DESTINATION share/${PROJECT_NAME}/systemd)

if(BUILD_TESTING)
  find_package(ament_cmake_test REQUIRED)
  ament_add_test(orma_relay_cargo_test
    COMMAND ${CARGO} test --release --locked -p orma-relay
    GENERATE_RESULT_FOR_RETURN_CODE_ZERO
    WORKING_DIRECTORY ${WORKSPACE}
    TIMEOUT 600
    ENV ${CARGO_ENV})
endif()

ament_package()
